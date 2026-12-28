//! Emit the general value profile. Every path that meets another passes its
//! owned lanes through `enter_join`, including loop back edges and exits.
use super::{
    Builder, Lowering, guard, one,
    sequences::{guard_pair, in_bounds},
};
use crate::composite::scalars::native_ssa::{
    aggregate::{Case, Emit, Shape},
    effects::VALUES,
    rows::Field,
    sequence::{Cell, Map},
    values::{Advance, ErrorText, Items, Operation, Part, Repeat, Same, Show},
};
use crate::composite::scalars::patterns::SumCase;
use crate::composite::scalars::runtime::{DIVISION_BY_ZERO, OVERFLOW};
use crate::native_ssa::{
    BlockId, Compare, Constant, Edge, Error, FunctionId, Math, Metadata, Op, SiteId, Terminator,
    Type, ValueId,
};

impl<'a> Lowering<'a> {
    pub(super) fn general(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        op: &'a Operation<'a>,
    ) -> Result<Vec<ValueId>, Error> {
        let source = self.plan.steps[index].src;
        let metadata = self.steps[index].metadata.clone();
        let metadata = &metadata;
        let shape = &self.steps[index].shape;
        match op {
            Operation::Checked(extents) => {
                for &(argument, extent, site) in extents {
                    let value = match &self.plan.steps[index].op {
                        crate::composite::scalars::ScalarOp::Construct(_, args) => args[argument],
                        _ => source,
                    };
                    let len = one(builder, *block, Op::Len(self.value(value)), metadata)?;
                    let extent = int(builder, *block, extent, metadata)?;
                    let differ = Op::Compare(Compare::Ne, len, extent);
                    let differ = one(builder, *block, differ, metadata)?;
                    guard_pair(builder, block, differ, site, [len, extent], metadata)?;
                }
                match &self.plan.steps[index].op {
                    crate::composite::scalars::ScalarOp::Unary(_) => {
                        Ok(self.values(source).to_vec())
                    }
                    _ => self.aggregate(builder, block, index),
                }
            }
            Operation::Transition(stop) => {
                let mut emit = Emit {
                    builder,
                    block: *block,
                    metadata,
                };
                let payload = shape.transition(*stop).0;
                let values = emit.widen(self.shape(source), payload, self.values(source))?;
                if let Shape::Product(_) = shape {
                    let flag = emit.one(Op::Const(Constant::Bool(*stop)))?;
                    return Ok([vec![flag], values].concat());
                }
                let case = if *stop { Case::Stop } else { Case::Continue };
                emit.tagged(shape, &case, values)
            }
            &Operation::Literal {
                ref items,
                cell,
                allocation: (allocate, refused),
                invalid,
            } => {
                let words = items.len() * if cell == Cell::Pair { 2 } else { 1 };
                let words = int(builder, *block, words as i64, metadata)?;
                let output = self.allocate(builder, block, allocate, refused, words, metadata)?;
                for (at, &item) in items.iter().enumerate() {
                    let at = int(builder, *block, at as i64, metadata)?;
                    self.store_item(builder, block, (output, cell), at, item, invalid, metadata)?;
                }
                Ok(vec![self.collection_owners[output].1])
            }
            &Operation::ToRange {
                bounds: (min, max),
                outside,
            } => {
                let value = self.value(source);
                for (compare, bound) in [(Compare::Lt, min), (Compare::Gt, max)] {
                    let bound = int(builder, *block, bound, metadata)?;
                    let bad = Op::Compare(compare, value, bound);
                    let bad = one(builder, *block, bad, metadata)?;
                    guard(builder, block, bad, outside, metadata)?;
                }
                Ok(vec![value])
            }
            Operation::Equal {
                rhs,
                negate,
                shape,
                lanes,
            } => {
                let left = self.widen(builder, *block, source, shape, metadata)?;
                let right = self.widen(builder, *block, *rhs, shape, metadata)?;
                let yes = one(builder, *block, Op::Const(Constant::Bool(true)), metadata)?;
                let no = one(builder, *block, Op::Const(Constant::Bool(false)), metadata)?;
                let mut equal = yes;
                for ((left, right), lane) in left.into_iter().zip(right).zip(lanes) {
                    let same = match *lane {
                        Same::Buffer(callee) => {
                            let call = Op::Call(callee, vec![left, right]);
                            one(builder, *block, call, metadata)?
                        }
                        Same::Deep(callee, refused) => {
                            let call = Op::Call(callee, vec![left, right]);
                            let result = builder.emit(*block, call, metadata.clone())?;
                            guard(builder, block, result[1], refused, metadata)?;
                            result[0]
                        }
                        Same::Text(callee, invalid) => {
                            let texts = [left, right];
                            self.same_text(builder, block, callee, texts, invalid, metadata)?
                        }
                        // The low halves are equal (`io_errors.rs`).
                        Same::Error => {
                            let apart = Op::WrapSub(left, right);
                            let apart = one(builder, *block, apart, metadata)?;
                            let half = int(builder, *block, VALUES as i64, metadata)?;
                            let low = Op::WrapMul(apart, half);
                            let low = one(builder, *block, low, metadata)?;
                            let zero = int(builder, *block, 0, metadata)?;
                            let same = Op::Compare(Compare::Eq, low, zero);
                            one(builder, *block, same, metadata)?
                        }
                        Same::Word => {
                            let same = Op::Compare(Compare::Eq, left, right);
                            one(builder, *block, same, metadata)?
                        }
                    };
                    equal = one(builder, *block, Op::Select(equal, same, no), metadata)?;
                }
                if *negate {
                    equal = one(
                        builder,
                        *block,
                        Op::Compare(Compare::Eq, equal, no),
                        metadata,
                    )?;
                }
                Ok(vec![equal])
            }
            &Operation::QuotientResult(rhs, limit) => {
                let [left, right] = [source, rhs].map(|slot| self.value(slot));
                // A division that fails gives zero, and only a zero divisor or
                // an overflow makes it fail.
                let divide = Op::Checked(Math::Div, left, right);
                let quotient = builder.emit(*block, divide, metadata.clone())?;
                let (value, failed) = (quotient[0], quotient[1]);
                if let Some(limit) = limit {
                    // It also failed if the divisor is zero, which is a value.
                    let zero = int(builder, *block, 0, metadata)?;
                    let divided = Op::Compare(Compare::Ne, right, zero);
                    let divided = one(builder, *block, divided, metadata)?;
                    let no = Op::Const(Constant::Bool(false));
                    let no = one(builder, *block, no, metadata)?;
                    let beyond = Op::Select(failed, divided, no);
                    let beyond = one(builder, *block, beyond, metadata)?;
                    guard(builder, block, beyond, limit, metadata)?;
                }
                let mut emit = Emit {
                    builder,
                    block: *block,
                    metadata,
                };
                let zero = emit.one(Op::Const(Constant::I64(0)))?;
                let by_zero = emit.one(Op::Compare(Compare::Eq, right, zero))?;
                let division = emit.one(Op::Text(DIVISION_BY_ZERO.into()))?;
                let overflow = emit.one(Op::Text(OVERFLOW.into()))?;
                let reason = emit.one(Op::Select(by_zero, division, overflow))?;
                let none = emit.one(Op::EmptyText)?;
                let reason = emit.one(Op::Select(failed, reason, none))?;
                let [ok, error] = [SumCase::Ok, SumCase::Err].map(Case::Sum);
                let [ok, error] = [ok, error].map(|case| shape.alternative(&case));
                let [good, bad] = [ok.0, error.0].map(|tag| Op::Const(Constant::I64(tag as i64)));
                let (good, bad) = (emit.one(good)?, emit.one(bad)?);
                let tag = emit.one(Op::Select(failed, bad, good))?;
                let mut values = vec![tag; shape.width()];
                values[ok.2.start] = value;
                values[error.2.start] = reason;
                Ok(values)
            }
            &Operation::Trim { callee, invalid } => {
                let call = Op::Call(callee, vec![self.value(source)]);
                let result = builder.emit(*block, call, metadata.clone())?;
                let zero = int(builder, *block, 0, metadata)?;
                let bad = Op::Compare(Compare::Ne, result[1], zero);
                let bad = one(builder, *block, bad, metadata)?;
                guard(builder, block, bad, invalid, metadata)?;
                Ok(vec![result[0]])
            }
            &Operation::SliceBytes {
                callee,
                range: [start, end],
                invalid,
            } => {
                let bytes = int(builder, *block, 1, metadata)?;
                let args = vec![
                    self.value(source),
                    self.value(start),
                    self.value(end),
                    bytes,
                ];
                optional(builder, block, Op::Call(callee, args), invalid, metadata)
            }
            &Operation::Reduce {
                narrow,
                cell,
                ty,
                op,
                exact,
                range,
                overflow,
                invalid,
            } => {
                if let Some(range) = range
                    && !self.made(&range)
                {
                    let total = self.range_total(builder, block, op, &range, overflow, metadata)?;
                    return Ok(vec![total]);
                }
                let sites = [overflow, invalid];
                let Some(exact) = exact else {
                    return self.reduce(builder, block, (source, cell, ty), op, sites, metadata);
                };
                let items = (source, cell, exact);
                let total =
                    self.whole_total(builder, block, items, (op, narrow), sites, metadata)?;
                Ok(vec![total])
            }
            &Operation::RealFromDecimal { callee, invalid } => {
                let call = Op::Call(callee, vec![self.value(source)]);
                optional(builder, block, call, invalid, metadata)
            }
            Operation::Given => {
                let (.., value) = self.shape(source).alternative(&self.present(source));
                Ok(self.values(source)[value].to_vec())
            }
            Operation::Must { stop, error } => {
                self.must(builder, block, source, *stop, error.as_ref(), metadata)
            }
            Operation::Interpolate {
                parts,
                concat,
                extend,
                refused,
            } => {
                if let (Some(extend), [Part::Text(first), rest @ ..]) = (*extend, &parts[..]) {
                    // A later part may hold the text too, as in `f"{t} {Some(t)}"`.
                    let others: Vec<_> = (rest.iter().filter_map(Part::slot))
                        .flat_map(|slot| self.values(slot).iter().copied())
                        .collect();
                    let first = self.value(*first);
                    if let Some(owner) = self.takes(builder, first, &others, self.after(index)) {
                        let helpers = [extend, *concat];
                        return self
                            .append(builder, block, owner, rest, helpers, *refused, metadata);
                    }
                }
                // Copy each text once, not into a list of pieces first.
                if let Some(extend) = *extend
                    && parts.iter().all(Part::is_text)
                {
                    let empty = one(builder, *block, Op::EmptyOwner(Type::TEXT), metadata)?;
                    let owner = self.collection_owners.len();
                    self.collection_owners.push((Type::TEXT, empty));
                    let helpers = [extend, *concat];
                    return self.append(builder, block, owner, parts, helpers, *refused, metadata);
                }
                self.interpolate(builder, block, parts, *concat, *refused, metadata)
            }
            Operation::Concat(spec) => self.concat(builder, block, index, spec, metadata),
            Operation::MapErr { input, mapper } => {
                let from = self.shape(source);
                let values = self.values(source).to_vec();
                let [ok, error] = [SumCase::Ok, SumCase::Err].map(Case::Sum);
                let (tag, payload, range) = from.alternative(&ok);
                let copy = self.steps[index].join;
                let join = self
                    .begin_join(builder, shape.types(), copy, metadata)?
                    .lending();
                let is_ok = Emit {
                    builder,
                    block: *block,
                    metadata,
                }
                .tag_test(values[0], tag)?;
                let yes = builder.block(&[], metadata.clone())?;
                let no = builder.block(&[], metadata.clone())?;
                builder.terminate(
                    *block,
                    Terminator::Branch(is_ok, Edge::new(yes, []), Edge::new(no, [])),
                    metadata.clone(),
                )?;
                let owners = self.collection_owners.clone();
                let mut emit = Emit {
                    builder,
                    block: yes,
                    metadata,
                };
                let kept = emit.widen(payload, shape.alternative(&ok).1, &values[range])?;
                let kept = emit.tagged(shape, &ok, kept)?;
                let at = self.entry(index);
                self.enter_join(builder, yes, &join, kept, at, metadata)?;
                self.restore_collection_owners(&owners);
                let (_, _, range) = from.alternative(&error);
                self.define(builder, *input, values[range].to_vec());
                let end = self.region_steps(builder, no, mapper.steps.clone())?;
                let target = shape.alternative(&error).1;
                let mapped = self.widen(builder, end, mapper.result, target, metadata)?;
                let mapped = Emit {
                    builder,
                    block: end,
                    metadata,
                }
                .tagged(shape, &error, mapped)?;
                let at = self.region_end(index, 0);
                self.enter_join(builder, end, &join, mapped, at, metadata)?;
                *block = join.block;
                self.finish_join(builder, join)
            }
            Operation::Repeat(spec) => match spec.segments {
                Some(segments) => {
                    self.repeat_segments(builder, block, index, spec, segments, metadata)
                }
                None => self.repeat(builder, block, index, spec, metadata),
            },
            &Operation::Shrinks {
                previous,
                negative,
                grows,
                below,
            } => {
                let [before, size] = [previous, source].map(|slot| self.value(slot));
                let mut emit = Emit {
                    builder,
                    block: *block,
                    metadata,
                };
                let zero = emit.one(Op::Const(Constant::I64(0)))?;
                let no = emit.one(Op::Const(Constant::Bool(false)))?;
                let first = emit.one(Op::Compare(Compare::Lt, before, zero))?;
                let under = emit.one(Op::Compare(Compare::Lt, size, zero))?;
                let start = emit.one(Op::Select(first, under, no))?;
                let larger = emit.one(Op::Compare(Compare::Ge, size, before))?;
                let larger = emit.one(Op::Select(first, no, larger))?;
                let without_sign = emit.one(Op::WrapSub(zero, size))?;
                guard(builder, block, start, negative, metadata)?;
                guard_pair(builder, block, larger, grows, [before, size], metadata)?;
                let lanes = [before, without_sign];
                guard_pair(builder, block, under, below, lanes, metadata)?;
                Ok(vec![size])
            }
            &Operation::BadOffset(spec) => {
                self.bad_segment_offset(builder, block, index, spec, metadata)
            }
            &Operation::Bytes(op) => self.byte_value(builder, block, index, op),
            &Operation::Elementwise(spec) => self.elementwise(builder, block, spec, metadata),
            Operation::Order(spec) => self.order(builder, block, source, spec, metadata),
            Operation::Cellwise(spec) => self.cellwise(builder, block, spec, metadata),
            Operation::Codec(op) => self.codec(builder, block, index, op, metadata),
            &Operation::RuneIds(spec) => self.rune_ids(builder, block, index, spec, metadata),
            &Operation::Sort(spec) => self.sort(builder, block, index, spec),
            Operation::Matrix(op) => self.matrix(builder, block, source, op, metadata),
        }
    }

    fn repeat(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        spec: &Repeat<'a>,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let source = self.plan.steps[index].src;
        if let Some(site) = spec.negative {
            let zero = int(builder, *block, 0, metadata)?;
            let negative = Op::Compare(Compare::Lt, self.value(source), zero);
            let negative = one(builder, *block, negative, metadata)?;
            guard(builder, block, negative, site, metadata)?;
        }
        let output = match (spec.output, spec.items) {
            (Some(storage), Some((items, _))) => {
                let count = self.loop_count(builder, *block, source, items, metadata)?;
                let owner = self.allocate_items(builder, block, storage, count, metadata)?;
                Some((storage, owner))
            }
            _ => None,
        };
        let result = self.cycle(builder, block, index, spec, None, output, metadata)?;
        Ok(output.map_or(result, |(_, owner)| vec![self.collection_owners[owner].1]))
    }

    /// How many items a loop has.
    pub(super) fn loop_count(
        &self,
        builder: &mut Builder<'_>,
        block: BlockId,
        source: usize,
        items: Items,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        match items {
            Items::Cells(cell) => self.item_count(builder, block, source, cell, metadata),
            Items::Rows(_) => Ok(self.values(source)[1]),
        }
    }

    /// Run the body once per item or count, or for the items of one segment,
    /// given as its start and end. The header and the exit are joins: each
    /// iteration hands an independent owner of every state lane to the next,
    /// and the owners it replaces end with the iteration. A scan also copies
    /// each state into its output, an owner older than the loop, and returns
    /// nothing.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn cycle(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        spec: &Repeat<'a>,
        segment: Option<(ValueId, ValueId)>,
        output: Option<((Cell, FunctionId, SiteId), usize)>,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let source = self.plan.steps[index].src;
        let copy = self.steps[index].join;
        let [ok, error] = [SumCase::Ok, SumCase::Err].map(Case::Sum);
        const UNIT: &Shape = &Shape::Empty;
        let state = spec.state.map_or(UNIT, |(state, _)| self.shape(state));
        let shape = match segment {
            Some(_) => state,
            None => &self.steps[index].shape,
        };
        let zero = int(builder, *block, 0, metadata)?;
        let results = if output.is_some() {
            vec![]
        } else {
            shape.types()
        };
        let exit = self.begin_join(builder, results, copy, metadata)?;
        let mut types = vec![Type::I64];
        types.extend(state.types());
        types.extend(spec.size.map(|_| Type::I64));
        let header = self.begin_join(builder, types, copy, metadata)?;
        let mut enter = vec![segment.map_or(zero, |(start, _)| start)];
        if let Some((_, seed)) = spec.state {
            enter.extend(self.widen(builder, *block, seed, state, metadata)?);
        }
        enter.extend(spec.size.map(|_| self.value(source)));
        // A later segment reads the seed again.
        let at = segment.map_or_else(|| self.entry(index), |_| None);
        self.enter_join(builder, *block, &header, enter, at, metadata)?;
        let top = header.block;
        let values = self.finish_join(builder, header.clone())?;
        let (lane, current) = (values[0], &values[1..=state.width()]);
        let owners = self.collection_owners.clone();
        // The next iteration reads whatever this loop did not acquire.
        let floor = self.hold(header.owners);
        let count = match (segment, spec.items) {
            (Some((_, end)), _) => end,
            (_, Some((items, _))) => self.loop_count(builder, top, source, items, metadata)?,
            (_, None) => self.value(source),
        };
        let mut work = builder.block(&[], metadata.clone())?;
        // A size has no count beside it: only a Stop or a failure ends the loop.
        let done = if spec.size.is_some() {
            let enter = Terminator::Jump(Edge::new(work, []));
            builder.terminate(top, enter, metadata.clone())?;
            None
        } else {
            let more = Op::Compare(Compare::Lt, lane, count);
            let more = one(builder, top, more, metadata)?;
            let done = builder.block(&[], metadata.clone())?;
            let next = Terminator::Branch(more, Edge::new(work, []), Edge::new(done, []));
            builder.terminate(top, next, metadata.clone())?;
            Some(done)
        };
        let finish = |builder: &mut Builder<'_>, block, case: Option<&Case>, values: &[ValueId]| {
            let mut emit = Emit {
                builder,
                block,
                metadata,
            };
            match case {
                Some(case) => {
                    let values = emit.widen(state, shape.alternative(case).1, values)?;
                    emit.tagged(shape, case, values)
                }
                None => emit.widen(state, shape, values),
            }
        };
        let last = if spec.fuel {
            Some(&error)
        } else {
            (spec.advance == Advance::Try).then_some(&ok)
        };
        if let Some(done) = done {
            let result = if output.is_some() {
                vec![]
            } else {
                finish(builder, done, last, current)?
            };
            self.enter_join(builder, done, &exit, result, None, metadata)?;
            self.collection_owners.clone_from(&owners);
        }

        if spec.items.is_some() {
            let negative = Op::Compare(Compare::Lt, lane, zero);
            let negative = one(builder, work, negative, metadata)?;
            guard(builder, &mut work, negative, spec.invalid, metadata)?;
        }
        if let Some((Items::Rows(row), item)) = spec.items {
            // The header proved the lane is below the first extent.
            let values = self.matrix_row(builder, &mut work, source, lane, row, metadata)?;
            self.define(builder, item, values);
        }
        if let Some((Items::Cells(cell), item)) = spec.items {
            if segment.is_some() && cell.is_words() && cell != Cell::Pair {
                // The header compares with the end of the segment.
                let items = self.value(source);
                in_bounds(builder, &mut work, items, lane, spec.invalid, metadata)?;
            }
            let map = Map {
                source,
                cell,
                item,
                body: spec.body,
            };
            self.bind_item(builder, &mut work, &map, lane, spec.invalid, metadata)?;
        }
        if let Some((slot, _)) = spec.state {
            self.define(builder, slot, current.to_vec());
        }
        if let Some((previous, _)) = spec.size {
            self.define(builder, previous, vec![values[1 + state.width()]]);
        }
        let next = if spec.advance == Advance::Try {
            let at = self.region_end(index, 0);
            let values = self.boundary(builder, &mut work, spec.body, shape, copy, at, metadata)?;
            let (tag, payload, range) = shape.alternative(&ok);
            let good = Emit {
                builder,
                block: work,
                metadata,
            }
            .tag_test(values[0], tag)?;
            let stop = builder.block(&[], metadata.clone())?;
            work = self.leave(builder, work, good, stop, metadata)?;
            let before = self.collection_owners.clone();
            let widened = Emit {
                builder,
                block: work,
                metadata,
            }
            .widen(payload, state, &values[range])?;
            self.enter_join(builder, stop, &exit, values, None, metadata)?;
            self.collection_owners = before;
            self.check_state(builder, &mut work, index, &widened, false)?;
            widened
        } else {
            work = self.region_steps(builder, work, spec.body.steps.clone())?;
            let result = spec.body.result;
            match (spec.state, spec.advance) {
                (None, _) => vec![],
                (Some(_), Advance::Transition) => {
                    let from = self.shape(result);
                    let values = self.values(result).to_vec();
                    let (payload, range) = from.transition(false);
                    let (last, end) = from.transition(true);
                    let go = match from {
                        Shape::Product(_) => Constant::Bool(false),
                        _ => Constant::I64(from.alternative(&Case::Continue).0 as i64),
                    };
                    let go = one(builder, work, Op::Const(go), metadata)?;
                    let go = Op::Compare(Compare::Eq, values[0], go);
                    let go = one(builder, work, go, metadata)?;
                    let mut stop = builder.block(&[], metadata.clone())?;
                    work = self.leave(builder, work, go, stop, metadata)?;
                    let before = self.collection_owners.clone();
                    // Both cases of the fuel, or the plain result.
                    let target = if spec.fuel {
                        shape.alternative(&ok).1
                    } else {
                        shape
                    };
                    let mut result = Emit {
                        builder,
                        block: stop,
                        metadata,
                    }
                    .widen(last, target, &values[end])?;
                    self.check_state(builder, &mut stop, index, &result, true)?;
                    if spec.fuel {
                        result = Emit {
                            builder,
                            block: stop,
                            metadata,
                        }
                        .tagged(shape, &ok, result)?;
                    }
                    self.enter_join(builder, stop, &exit, result, None, metadata)?;
                    self.collection_owners = before;
                    let next = Emit {
                        builder,
                        block: work,
                        metadata,
                    }
                    .widen(payload, state, &values[range])?;
                    self.check_state(builder, &mut work, index, &next, false)?;
                    next
                }
                (Some(_), _) => {
                    let next = self.widen(builder, work, result, state, metadata)?;
                    self.check_state(builder, &mut work, index, &next, false)?;
                    next
                }
            }
        };
        if let Some(((cell, _, refused), owner)) = output {
            let sites = [refused, spec.invalid];
            let to = (owner, cell);
            self.store_state(builder, &mut work, to, lane, state, &next, sites, metadata)?;
        }
        let step = int(builder, work, 1, metadata)?;
        // The header proved lane < count, so lane + 1 cannot wrap.
        let mut back = vec![one(builder, work, Op::WrapAdd(lane, step), metadata)?];
        back.extend(next);
        back.extend(spec.size.map(|(_, now)| self.value(now)));
        self.enter_join(builder, work, &header, back, None, metadata)?;
        self.unhold(floor);
        // Header parameters dominate the exit.
        self.rebind_collection_owners(owners[..exit.owners].iter().map(|&(_, owner)| owner));
        *block = exit.block;
        self.finish_join(builder, exit)
    }

    /// Copy the state of a scan into item `lane` of its output.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn store_state(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        to: (usize, Cell),
        lane: ValueId,
        state: &Shape,
        values: &[ValueId],
        [refused, invalid]: [SiteId; 2],
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let Cell::Row(row) = to.1 else {
            return self.store_values(builder, block, to, lane, values, invalid, metadata);
        };
        let shape = self.layouts().shape(row);
        let values = Emit {
            builder,
            block: *block,
            metadata,
        }
        .widen(state, shape, values)?;
        let output = self.collection_owners[to.0].1;
        let sites = [refused, invalid];
        self.write_lanes(
            builder, block, output, shape, 0, lane, &values, sites, metadata,
        )
    }

    /// Continue in a new block while `go` holds, and otherwise in `stop`.
    fn leave(
        &self,
        builder: &mut Builder<'_>,
        block: BlockId,
        go: ValueId,
        stop: BlockId,
        metadata: &Metadata,
    ) -> Result<BlockId, Error> {
        let next = builder.block(&[], metadata.clone())?;
        builder.terminate(
            block,
            Terminator::Branch(go, Edge::new(next, []), Edge::new(stop, [])),
            metadata.clone(),
        )?;
        Ok(next)
    }

    /// Append parts to an owner of text that this step may take.
    #[allow(clippy::too_many_arguments)]
    fn append(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        owner: usize,
        parts: &[Part<'_>],
        [extend, concat]: [FunctionId; 2],
        refused: SiteId,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        for part in parts {
            let text = match *part {
                Part::Literal(text) => one(builder, *block, Op::Text(text.into()), metadata)?,
                Part::Text(slot) => self.value(slot),
                _ => {
                    let part = std::slice::from_ref(part);
                    self.interpolate(builder, block, part, concat, refused, metadata)?[0]
                }
            };
            let call = Op::Call(extend, vec![self.collection_owners[owner].1, text]);
            let grown = builder.emit(*block, call, metadata.clone())?;
            guard(builder, block, grown[1], refused, metadata)?;
            self.collection_owners[owner].1 = grown[0];
        }
        Ok(vec![self.collection_owners[owner].1])
    }

    /// Format every part into one new text.
    fn interpolate(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        parts: &[Part<'_>],
        concat: FunctionId,
        refused: SiteId,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        if let [Part::Show(show)] = parts {
            return Ok(vec![self.show(builder, block, show, refused, metadata)?]);
        }
        let count = int(builder, *block, parts.len() as i64, metadata)?;
        let schema = int(builder, *block, Field::String as i64, metadata)?;
        let call = Op::Call(self.access().allocate, vec![count, schema]);
        self.build(builder, block, call, Type::ROWS, refused, metadata)?;
        let pieces = self.collection_owners.len() - 1;
        let set_text = self.access().set_text;
        for (at, part) in parts.iter().enumerate() {
            let at = int(builder, *block, at as i64, metadata)?;
            let field = int(builder, *block, 0, metadata)?;
            let (callee, value) = match part {
                &Part::Literal(text) => {
                    let text = one(builder, *block, Op::Text(text.into()), metadata)?;
                    (set_text, text)
                }
                Part::Text(slot) => (set_text, self.value(*slot)),
                Part::Format(callee, slot) => (*callee, self.value(*slot)),
                &Part::Error(callee, failure, slot) => {
                    let error = self.value(slot);
                    let text = self.error_text(builder, block, callee, failure, error, metadata)?;
                    (set_text, text)
                }
                Part::Show(show) => (
                    set_text,
                    self.show(builder, block, show, refused, metadata)?,
                ),
            };
            let pieces = self.collection_owners[pieces].1;
            let mut args = vec![pieces, at, field, value];
            if callee == set_text {
                // A row is one text, of two words.
                args.push(int(builder, *block, 2, metadata)?);
                args.push(field);
            }
            let call = Op::Call(callee, args);
            let stored = one(builder, *block, call, metadata)?;
            let no = one(builder, *block, Op::Const(Constant::Bool(false)), metadata)?;
            let bad = one(
                builder,
                *block,
                Op::Compare(Compare::Eq, stored, no),
                metadata,
            )?;
            guard(builder, block, bad, refused, metadata)?;
        }
        let call = Op::Call(concat, vec![self.collection_owners[pieces].1]);
        self.build(builder, block, call, Type::TEXT, refused, metadata)
    }

    /// The value of an `Ok` or `Some`, or the end of the program with the error.
    fn must(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        source: usize,
        stop: SiteId,
        error: Option<&ErrorText>,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let shape = self.shape(source);
        let values = self.values(source).to_vec();
        let (tag, _, value) = shape.alternative(&self.present(source));
        let holds = Emit {
            builder,
            block: *block,
            metadata,
        }
        .tag_test(values[0], tag)?;
        let next = builder.block(&[], metadata.clone())?;
        let redirected = builder.redirected();
        let absent = match redirected {
            Some(target) => target,
            None => builder.block(&[], metadata.clone())?,
        };
        let branch = Terminator::Branch(holds, Edge::new(next, []), Edge::new(absent, []));
        builder.terminate(*block, branch, metadata.clone())?;
        *block = next;
        let value = values[value].to_vec();
        if redirected.is_some() {
            return Ok(value);
        }
        let Some(error) = error else {
            let end = Terminator::Fail {
                site: stop,
                lane: None,
            };
            builder.terminate(absent, end, metadata.clone())?;
            return Ok(value);
        };
        let (.., range) = shape.alternative(&Case::Sum(SumCase::Err));
        let error_value = values[range].to_vec();
        let mut end = absent;
        let keep = match error {
            &ErrorText::Text(keep) => Op::Call(keep, error_value),
            &ErrorText::Io(keep) => {
                let zero = int(builder, end, 0, metadata)?;
                Op::Call(keep, vec![self.context(), zero, error_value[0]])
            }
            ErrorText::Made {
                parts,
                concat,
                keep,
                refused,
            } => {
                let owners = self.collection_owners.clone();
                let whole = self.slots[source].replace(error_value);
                let text = self.interpolate(builder, &mut end, parts, *concat, *refused, metadata);
                self.slots[source] = whole;
                self.collection_owners = owners;
                Op::Call(*keep, text?)
            }
        };
        let kept = builder.emit(end, keep, metadata.clone())?;
        let term = Terminator::FailLanes {
            site: stop,
            lanes: vec![kept[0], kept[1]],
        };
        builder.terminate(end, term, metadata.clone())?;
        Ok(value)
    }

    /// An owner of the text that the runtime writes for a value.
    fn show(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        show: &Show,
        refused: SiteId,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        let values = self.values(show.slot).to_vec();
        let row = self.message(builder, block, show.row, &values, metadata)?;
        let row = self.collection_owners[row].1;
        let layout = Op::Text(show.layout.as_str().into());
        let layout = one(builder, *block, layout, metadata)?;
        let Some(failure) = show.host else {
            let call = Op::Call(show.callee, vec![row, layout]);
            return Ok(self.build(builder, block, call, Type::TEXT, refused, metadata)?[0]);
        };
        let zero = int(builder, *block, 0, metadata)?;
        let call = Op::Call(show.callee, vec![self.context(), zero, row, layout]);
        let text = builder.emit(*block, call, metadata.clone())?;
        super::effects::aborted(builder, block, text[0], failure, metadata)?;
        self.own_text(text[2]);
        Ok(text[2])
    }
}

fn int(
    builder: &mut Builder<'_>,
    block: BlockId,
    value: i64,
    metadata: &Metadata,
) -> Result<ValueId, Error> {
    one(builder, block, Op::Const(Constant::I64(value)), metadata)
}

/// The Option lanes of a text helper whose status is zero for a value, one for
/// none and two for invalid UTF-8.
fn optional(
    builder: &mut Builder<'_>,
    block: &mut BlockId,
    call: Op,
    invalid: SiteId,
    metadata: &Metadata,
) -> Result<Vec<ValueId>, Error> {
    let result = builder.emit(*block, call, metadata.clone())?;
    let two = int(builder, *block, 2, metadata)?;
    let bad = Op::Compare(Compare::Eq, result[1], two);
    let bad = one(builder, *block, bad, metadata)?;
    guard(builder, block, bad, invalid, metadata)?;
    let unit = int(builder, *block, 1, metadata)?;
    let tag = one(builder, *block, Op::WrapSub(unit, result[1]), metadata)?;
    Ok(vec![tag, result[0]])
}

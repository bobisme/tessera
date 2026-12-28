//! Ordered Seq Int loops with static callback bodies and explicit owner moves.
use super::{Builder, Lowering, checked_op, guard, guard_u8, guard_with_lane, leave, one};
use crate::composite::scalars::native_ssa::sequence::{
    BUFFER, Cell, Flatten, Loop, Map, Operation, Producer, part_literal,
};
use crate::composite::scalars::{Kind, ScalarOp, ranges::Made};
use crate::native_ssa::{
    BlockId, Compare, Constant, Edge, Error, FunctionId, Math, Metadata, Op, SiteId, Terminator,
    Type, ValueId,
};

impl Lowering<'_> {
    pub(super) fn sequence(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        op: Operation<'_>,
    ) -> Result<ValueId, Error> {
        let source_slot = self.plan.steps[index].src;
        let metadata = &self.steps[index].metadata;
        match op {
            Operation::Length => one(builder, *block, Op::Len(self.value(source_slot)), metadata),
            Operation::Index {
                offset,
                truth,
                failure,
            } => {
                let offset = self.value(offset);
                let items = self.value(source_slot);
                // The storage verifier takes these checks as its proof.
                let zero = constant(builder, *block, 0, metadata)?;
                let count = one(builder, *block, Op::Len(items), metadata)?;
                for (compare, bound) in [(Compare::Lt, zero), (Compare::Ge, count)] {
                    let bad = Op::Compare(compare, offset, bound);
                    let bad = one(builder, *block, bad, metadata)?;
                    guard_with_lane(builder, block, bad, failure, Some(offset), metadata)?;
                }
                let load = Op::Load(items, offset);
                let item = builder.emit(*block, load, metadata.clone())?[0];
                if !truth {
                    return Ok(item);
                }
                let zero = constant(builder, *block, 0, metadata)?;
                let truth = Op::Compare(Compare::Ne, item, zero);
                one(builder, *block, truth, metadata)
            }
            Operation::Loop(spec) => self.sequence_loop(builder, block, index, source_slot, spec),
            Operation::Literal {
                items,
                allocation: (allocate, site),
                invalid_cursor,
            } => {
                let metadata = metadata.clone();
                let count = constant(builder, *block, items.len() as i64, &metadata)?;
                let output = self.allocate(builder, block, allocate, site, count, &metadata)?;
                for (offset, &item) in items.iter().enumerate() {
                    let at = constant(builder, *block, offset as i64, &metadata)?;
                    let value = self.value(item);
                    self.store(builder, block, output, at, value, invalid_cursor, &metadata)?;
                }
                Ok(self.collection_owners[output].1)
            }
            Operation::Slice {
                cell,
                range,
                bounds,
                allocation,
                invalid_cursor,
            } => {
                let metadata = metadata.clone();
                let range = range.map(|slot| self.value(slot));
                self.slice(
                    builder,
                    block,
                    (source_slot, cell),
                    range,
                    bounds,
                    allocation,
                    invalid_cursor,
                    &metadata,
                )
            }
            Operation::Filter {
                cell,
                mask,
                mismatch,
                allocation,
                invalid_cursor,
            } => {
                let metadata = metadata.clone();
                self.filter(
                    builder,
                    block,
                    (source_slot, cell),
                    mask,
                    mismatch,
                    allocation,
                    invalid_cursor,
                    &metadata,
                )
            }
            Operation::Flatten(spec) => self.flatten(builder, block, index, spec),
            Operation::Alias => Ok(self.value(source_slot)),
            Operation::CallbackInput => unreachable!("bound by the enclosing sequence loop"),
        }
    }

    fn sequence_loop(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        source_slot: usize,
        spec: Loop<'_>,
    ) -> Result<ValueId, Error> {
        let metadata = self.steps[index].metadata.clone();
        let metadata = &metadata;
        let invalid = spec.invalid_cursor;
        let output = if let Some((cell, allocate, site)) = spec.output {
            let count = self.item_count(builder, *block, source_slot, spec.cell, metadata)?;
            let storage = (cell, allocate, site);
            let owner = self.allocate_items(builder, block, storage, count, metadata)?;
            Some((cell, owner, site))
        } else {
            None
        };
        let source = Map {
            source: source_slot,
            cell: spec.cell,
            item: spec.item,
            body: spec.body,
        };
        let text_state = match spec.state {
            Some((_, seed)) if self.plan.slots[seed] == Kind::String => {
                let seed = self.value(seed);
                Some(self.begin_text_state(builder, block, seed, metadata)?)
            }
            _ => None,
        };
        let carried = self.collection_owners.len();
        // A text accumulator is a state lane that the loop also owns.
        let seed: Vec<_> = spec
            .state
            .iter()
            .map(|&(_, seed)| {
                text_state.map_or_else(|| self.value(seed), |at| self.collection_owners[at].1)
            })
            .collect();
        let end = self.counted_loop(
            builder,
            block,
            Extent::Items(source_slot, spec.cell),
            seed,
            invalid,
            metadata,
            |this, builder, work, lane, state| {
                this.bind_item(builder, work, &source, lane, invalid, metadata)?;
                if let Some((slot, _)) = spec.state {
                    this.define(builder, slot, vec![state[0]]);
                }
                *work = this.region_steps(builder, *work, spec.body.steps.clone())?;
                if let Some((Cell::Row(row), owner, site)) = output {
                    this.write_row(
                        builder,
                        work,
                        (owner, row),
                        lane,
                        spec.body.result,
                        [site, invalid],
                        metadata,
                    )?;
                } else if let Some((cell, owner, _)) = output {
                    this.store_item(
                        builder,
                        work,
                        (owner, cell),
                        lane,
                        spec.body.result,
                        invalid,
                        metadata,
                    )?;
                }
                if let Some(at) = text_state {
                    let next = this.value(spec.body.result);
                    this.advance_text_state(builder, work, at, carried, next, metadata)?;
                    return Ok(vec![this.collection_owners[at].1]);
                }
                Ok(spec
                    .state
                    .iter()
                    .map(|_| this.value(spec.body.result))
                    .collect())
            },
        )?;
        Ok(output.map_or_else(|| end[0], |(_, owner, _)| self.collection_owners[owner].1))
    }

    /// Allocate a sequence of `count` items and return its owner index.
    pub(super) fn allocate_items(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        (cell, allocate, refused): (Cell, FunctionId, SiteId),
        mut count: ValueId,
        metadata: &Metadata,
    ) -> Result<usize, Error> {
        if cell == Cell::Pair {
            count = scaled(builder, block, count, 2, refused, metadata)?;
        }
        if let Cell::Row(row) = cell {
            self.allocate_rows(builder, block, row, count, refused, metadata)
        } else {
            self.allocate(builder, block, allocate, refused, count, metadata)
        }
    }

    /// The number of logical items in the span of `slot`.
    pub(super) fn item_count(
        &self,
        builder: &mut Builder<'_>,
        block: BlockId,
        slot: usize,
        cell: Cell,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        let words = one(builder, block, Op::Len(self.value(slot)), metadata)?;
        if cell != Cell::Pair {
            return Ok(words);
        }
        let two = constant(builder, block, 2, metadata)?;
        one(builder, block, Op::Checked(Math::Div, words, two), metadata)
    }

    /// Load item `lane` of the source into the callback's item slot.
    pub(super) fn bind_item(
        &mut self,
        builder: &mut Builder<'_>,
        work: &mut BlockId,
        map: &Map<'_>,
        lane: ValueId,
        invalid: SiteId,
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let from = (map.source, map.cell);
        let item = self.item(builder, work, from, lane, invalid, metadata)?;
        self.define(builder, map.item, item);
        Ok(())
    }

    /// The lanes of item `lane` of the sequence in `slot`.
    pub(super) fn item(
        &mut self,
        builder: &mut Builder<'_>,
        work: &mut BlockId,
        (slot, cell): (usize, Cell),
        lane: ValueId,
        invalid: SiteId,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let input = self.value(slot);
        Ok(match cell {
            // The loop header proved the lane is inside the span.
            Cell::Int => vec![one(builder, *work, Op::Load(input, lane), metadata)?],
            Cell::Bool => {
                let word = one(builder, *work, Op::Load(input, lane), metadata)?;
                let zero = constant(builder, *work, 0, metadata)?;
                vec![one(
                    builder,
                    *work,
                    Op::Compare(Compare::Ne, word, zero),
                    metadata,
                )?]
            }
            Cell::Pair => {
                let mut item = Vec::with_capacity(2);
                for at in pair_offsets(builder, *work, lane, metadata)? {
                    in_bounds(builder, work, input, at, invalid, metadata)?;
                    item.push(one(builder, *work, Op::Load(input, at), metadata)?);
                }
                item
            }
            Cell::Row(row) => self.read_row(builder, work, input, row, lane, invalid, metadata)?,
        })
    }

    /// Store the callback result in `slot` as item `lane` of an owner.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn store_item(
        &mut self,
        builder: &mut Builder<'_>,
        work: &mut BlockId,
        (owner, cell): (usize, Cell),
        lane: ValueId,
        slot: usize,
        invalid: SiteId,
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let values = self.values(slot).to_vec();
        let owner = (owner, cell);
        self.store_values(builder, work, owner, lane, &values, invalid, metadata)
    }

    /// Store the lanes of one value as item `lane` of an owner.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn store_values(
        &mut self,
        builder: &mut Builder<'_>,
        work: &mut BlockId,
        (owner, cell): (usize, Cell),
        lane: ValueId,
        values: &[ValueId],
        invalid: SiteId,
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let output = self.collection_owners[owner].1;
        let word = match cell {
            Cell::Int => values[0],
            Cell::Bool => {
                let zero = constant(builder, *work, 0, metadata)?;
                let unit = constant(builder, *work, 1, metadata)?;
                one(builder, *work, Op::Select(values[0], unit, zero), metadata)?
            }
            Cell::Pair => {
                let offsets = pair_offsets(builder, *work, lane, metadata)?;
                for (at, &word) in offsets.into_iter().zip(values) {
                    self.store(builder, work, owner, at, word, invalid, metadata)?;
                }
                return Ok(());
            }
            Cell::Row(_) => unreachable!("rows are written field by field"),
        };
        // The allocation succeeded with the input extent. Record its
        // exclusive upper bound separately for the storage checker.
        let len = one(builder, *work, Op::Len(output), metadata)?;
        let outside = one(
            builder,
            *work,
            Op::Compare(Compare::Ge, lane, len),
            metadata,
        )?;
        guard(builder, work, outside, invalid, metadata)?;
        one(builder, *work, Op::Store(output, lane, word), metadata)?;
        Ok(())
    }

    /// The sum or product of whole numbers, which stops only if the result does
    /// not fit. The loop checks each step, and the runtime takes over with all
    /// items if one does not fit.
    pub(super) fn whole_total(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        (source, cell, exact): (usize, Cell, FunctionId),
        (op, narrow): (Math, bool),
        [overflow, invalid]: [SiteId; 2],
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        let items = (source, cell, Type::I64);
        let sites = [overflow, invalid];
        if builder.redirected().is_some() {
            // A failed check in fused loops leads to the separate loops.
            let total = self.reduce(builder, block, items, op, sites, metadata)?[0];
            if narrow {
                guard_u8(builder, block, total, overflow, None, metadata)?;
            }
            return Ok(total);
        }
        let again = builder.block(&[], metadata.clone())?;
        let done = builder.block(&[Type::I64], metadata.clone())?;
        builder.redirect(Some(again));
        let quick = self.reduce(builder, block, items, op, sites, metadata);
        builder.redirect(None);
        let quick = Terminator::Jump(Edge::new(done, quick?));
        builder.terminate(*block, quick, metadata.clone())?;
        *block = again;
        let multiply = constant(builder, *block, i64::from(op == Math::Mul), metadata)?;
        let call = Op::Call(exact, vec![self.value(source), multiply]);
        let found = builder.emit(*block, call, metadata.clone())?;
        let no = one(builder, *block, Op::Const(Constant::Bool(false)), metadata)?;
        let bad = one(builder, *block, Op::Compare(Compare::Eq, found[1], no), metadata)?;
        guard(builder, block, bad, overflow, metadata)?;
        let exact = Terminator::Jump(Edge::new(done, vec![found[0]]));
        builder.terminate(*block, exact, metadata.clone())?;
        *block = done;
        let total = builder.params(done)?[0];
        if narrow {
            guard_u8(builder, block, total, overflow, None, metadata)?;
        }
        Ok(total)
    }

    /// Whether the list of a range exists. `statements_of` leaves out its steps
    /// if only this sum or product reads it.
    pub(super) fn made(&self, range: &Made) -> bool {
        self.slots[range.end].is_some()
    }

    /// The same for the numbers of a range, without a list: `totals::range_sum`
    /// and `totals::range_product`.
    pub(super) fn range_total(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        op: Math,
        range: &Made,
        overflow: SiteId,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        let [zero, unit, two] = [0, 1, 2].map(|n| constant(builder, *block, n, metadata));
        let [zero, unit, two] = [zero?, unit?, two?];
        let count = self.value(range.count);
        let start = range.low.map_or(zero, |low| self.value(low));
        let compare = |builder: &mut Builder<'_>, block, compare, a, b| {
            one(builder, block, Op::Compare(compare, a, b), metadata)
        };
        let empty = compare(builder, *block, Compare::Le, count, zero)?;
        let start = one(builder, *block, Op::Select(empty, zero, start), metadata)?;
        let count = one(builder, *block, Op::Select(empty, zero, count), metadata)?;
        let rest = one(builder, *block, Op::WrapSub(count, unit), metadata)?;
        let rest = one(builder, *block, Op::Select(empty, zero, rest), metadata)?;
        // The items of `map(offset ↦ low + offset, …)` in a program can be too
        // large, and then the step of the item fails.
        let last = match range.low {
            Some(_) => {
                let add = Op::Checked(Math::Add, start, rest);
                checked_op(builder, block, add, &self.steps[range.list - 2])?
            }
            None => rest,
        };
        if op == Math::Mul {
            // Without 0 the size only grows, and passes 64 bits at the latest
            // with the 21st number. With 0 there is nothing to multiply.
            let none = one(builder, *block, Op::Const(Constant::Bool(false)), metadata)?;
            let below = compare(builder, *block, Compare::Le, start, zero)?;
            let above = compare(builder, *block, Compare::Ge, last, zero)?;
            let has = one(builder, *block, Op::Select(below, above, none), metadata)?;
            let has = one(builder, *block, Op::Select(empty, none, has), metadata)?;
            let count = one(builder, *block, Op::Select(has, zero, count), metadata)?;
            let first = one(builder, *block, Op::Select(has, zero, unit), metadata)?;
            let extent = Extent::Count(count);
            let state = vec![first];
            let total = self.counted_loop(builder, block, extent, state, overflow, metadata, {
                |_, builder, work, lane, state| {
                    let item = one(builder, *work, Op::WrapAdd(start, lane), metadata)?;
                    let next = Op::Checked(Math::Mul, state[0], item);
                    let next = builder.emit(*work, next, metadata.clone())?;
                    guard(builder, work, next[1], overflow, metadata)?;
                    Ok(vec![next[0]])
                }
            })?;
            return Ok(total[0]);
        }
        // An odd count: count × middle. An even one: half × (first + last). Each
        // step fits if the result does.
        let half = Op::Checked(Math::Div, count, two);
        let half = builder.emit(*block, half, metadata.clone())?[0];
        let twice = one(builder, *block, Op::WrapAdd(half, half), metadata)?;
        let odd = compare(builder, *block, Compare::Ne, twice, count)?;
        let to = one(builder, *block, Op::Select(odd, half, rest), metadata)?;
        // At most the last number.
        let to = one(builder, *block, Op::WrapAdd(start, to), metadata)?;
        let from = one(builder, *block, Op::Select(odd, zero, start), metadata)?;
        let factor = one(builder, *block, Op::Select(odd, count, half), metadata)?;
        let mut total = to;
        for (op, with) in [(Math::Add, from), (Math::Mul, factor)] {
            let next = builder.emit(*block, Op::Checked(op, total, with), metadata.clone())?;
            guard(builder, block, next[1], overflow, metadata)?;
            total = next[0];
        }
        Ok(total)
    }

    /// Fold numbers with checked arithmetic, naming the item that overflows.
    pub(super) fn reduce(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        (source, cell, ty): (usize, Cell, Type),
        op: Math,
        [overflow, invalid]: [SiteId; 2],
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let start = u8::from(op == Math::Mul);
        let start = Op::Const(match ty {
            Type::F64 => Constant::F64(f64::from(start).to_bits()),
            Type::F32 => Constant::F32(f32::from(start).to_bits()),
            _ => Constant::I64(start.into()),
        });
        let start = one(builder, *block, start, metadata)?;
        self.counted_loop(
            builder,
            block,
            Extent::Items(source, cell),
            vec![start],
            invalid,
            metadata,
            |this, builder, work, lane, state| {
                let item = this.number(builder, work, source, cell, lane, invalid, metadata)?;
                let next = Op::Checked(op, state[0], item);
                let next = builder.emit(*work, next, metadata.clone())?;
                guard_with_lane(builder, work, next[1], overflow, Some(lane), metadata)?;
                Ok(vec![next[0]])
            },
        )
    }

    /// Allocate a fresh owner of `count` items and return its owner index.
    pub(super) fn allocate(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        allocate: crate::native_ssa::FunctionId,
        site: SiteId,
        count: ValueId,
        metadata: &Metadata,
    ) -> Result<usize, Error> {
        let allocated = builder.emit(*block, Op::Call(allocate, vec![count]), metadata.clone())?;
        guard(builder, block, allocated[1], site, metadata)?;
        self.collection_owners.push((BUFFER, allocated[0]));
        Ok(self.collection_owners.len() - 1)
    }

    /// Store into the current binding of an owner after proving the offset
    /// lies inside its extent; the storage checker sees both bounds.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn store(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        owner: usize,
        at: ValueId,
        value: ValueId,
        invalid: SiteId,
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let output = self.collection_owners[owner].1;
        in_bounds(builder, block, output, at, invalid, metadata)?;
        one(builder, *block, Op::Store(output, at, value), metadata)?;
        Ok(())
    }

    /// Run `body` once per item of `extent`, in order,
    /// carrying every live collection owner and the scalar `state` words.
    /// Pass `state` from one iteration to the next. An owner among it moves;
    /// every other owner dominates the loop, whose body leaves it in place.
    /// Owners that the body acquires end with the iteration.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn counted_loop(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        extent: Extent,
        state: Vec<ValueId>,
        invalid: SiteId,
        metadata: &Metadata,
        mut body: impl FnMut(
            &mut Self,
            &mut Builder<'_>,
            &mut BlockId,
            ValueId,
            &[ValueId],
        ) -> Result<Vec<ValueId>, Error>,
    ) -> Result<Vec<ValueId>, Error> {
        let zero = constant(builder, *block, 0, metadata)?;
        let unit = constant(builder, *block, 1, metadata)?;
        let owner_count = self.collection_owners.len();
        let mut enter = vec![zero];
        enter.extend(&state);
        let types: Vec<_> = enter.iter().map(|&value| builder.ty(value)).collect();
        let header = builder.block(&types, metadata.clone())?;
        let mut work = builder.block(&[], metadata.clone())?;
        let done = builder.block(&[], metadata.clone())?;
        builder.terminate(
            *block,
            Terminator::Jump(Edge::new(header, enter)),
            metadata.clone(),
        )?;
        let params = builder.params(header)?.to_vec();
        let (lane, current) = (params[0], &params[1..]);
        let owners: Vec<_> = self
            .collection_owners
            .iter()
            .map(|&(ty, owner)| {
                let at = state.iter().position(|&value| value == owner);
                (ty, at.map_or(owner, |at| current[at]))
            })
            .collect();
        self.rebind_collection_owners(owners.iter().map(|&(_, owner)| owner));
        let len = match extent {
            Extent::Items(slot, cell) => self.item_count(builder, header, slot, cell, metadata)?,
            Extent::Value(items) => one(builder, header, Op::Len(items), metadata)?,
            Extent::Count(count) => count,
            Extent::Owner(owner) => one(
                builder,
                header,
                Op::Len(self.collection_owners[owner].1),
                metadata,
            )?,
        };
        let more = one(
            builder,
            header,
            Op::Compare(Compare::Lt, lane, len),
            metadata,
        )?;
        builder.terminate(
            header,
            Terminator::Branch(more, Edge::new(work, []), Edge::new(done, [])),
            metadata.clone(),
        )?;
        let negative = one(
            builder,
            work,
            Op::Compare(Compare::Lt, lane, zero),
            metadata,
        )?;
        guard(builder, &mut work, negative, invalid, metadata)?;
        let floor = self.hold(owner_count);
        let next = body(self, builder, &mut work, lane, current)?;
        self.unhold(floor);
        self.end_scope(work, owner_count, &[]);
        // A valid i64 span has a length below i64::MAX, so lane + 1 fits.
        let advance = one(builder, work, Op::WrapAdd(lane, unit), metadata)?;
        let mut back = vec![advance];
        back.extend(next);
        builder.terminate(
            work,
            Terminator::Jump(Edge::new(header, back)),
            metadata.clone(),
        )?;
        // Header parameters dominate the single exit.
        self.restore_collection_owners(&owners);
        *block = done;
        Ok(current.to_vec())
    }

    /// Lower `range` and pass the sequence in `slot` to `consume` on every
    /// path. A lazy selection is consumed in each arm instead of joining
    /// buffer values; the join carries one Int word.
    fn tail_sequence(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        range: std::ops::Range<usize>,
        slot: usize,
        metadata: &Metadata,
        consume: &mut dyn FnMut(
            &mut Self,
            &mut Builder<'_>,
            &mut BlockId,
            usize,
        ) -> Result<Vec<ValueId>, Error>,
    ) -> Result<Vec<ValueId>, Error> {
        let select = (slot > range.start && slot == range.end)
            .then(|| &self.plan.steps[slot - 1])
            .and_then(|step| match &step.op {
                ScalarOp::Select { arms } => Some((step.src, arms)),
                _ => None,
            });
        let Some((condition, arms)) = select else {
            *block = self.region_steps(builder, *block, range)?;
            return consume(self, builder, block, slot);
        };
        *block = self.region_steps(builder, *block, range.start..arms[0].steps.start)?;
        let condition = self.value(condition);
        let owners = self.collection_owners.clone();
        let join = self.begin_join(builder, vec![Type::I64], None, metadata)?;
        let yes = builder.block(&[], metadata.clone())?;
        let no = builder.block(&[], metadata.clone())?;
        builder.terminate(
            *block,
            Terminator::Branch(condition, Edge::new(yes, []), Edge::new(no, [])),
            metadata.clone(),
        )?;
        for (arm, mut entry) in arms.iter().zip([yes, no]) {
            self.restore_collection_owners(&owners);
            let words = self.tail_sequence(
                builder,
                &mut entry,
                arm.steps.clone(),
                arm.result,
                metadata,
                consume,
            )?;
            self.enter_join(builder, entry, &join, words, None, metadata)?;
        }
        *block = join.block;
        self.finish_join(builder, join)
    }

    /// Copy the flat sequence in `source` into `output` starting at `at`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn copy_into(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        source: usize,
        output: usize,
        at: ValueId,
        invalid: SiteId,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        let source = self.value(source);
        self.copy_value(builder, block, source, output, at, invalid, metadata)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn copy_value(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        source: ValueId,
        output: usize,
        at: ValueId,
        invalid: SiteId,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        let end = self.counted_loop(
            builder,
            block,
            Extent::Value(source),
            vec![at],
            invalid,
            metadata,
            |this, builder, work, lane, state| {
                let value = one(builder, *work, Op::Load(source, lane), metadata)?;
                this.store(builder, work, output, state[0], value, invalid, metadata)?;
                let unit = constant(builder, *work, 1, metadata)?;
                // The store proved state[0] < len(output) <= i64::MAX.
                Ok(vec![one(
                    builder,
                    *work,
                    Op::WrapAdd(state[0], unit),
                    metadata,
                )?])
            },
        )?;
        Ok(end[0])
    }

    /// Copy a checked range. The interpreter converts the start, then the
    /// end, and only then compares both with the source.
    #[allow(clippy::too_many_arguments)]
    fn slice(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        (source, cell): (usize, Cell),
        [start, end]: [ValueId; 2],
        bounds: SiteId,
        (allocate, refused): (FunctionId, SiteId),
        invalid: SiteId,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        let zero = constant(builder, *block, 0, metadata)?;
        for endpoint in [start, end] {
            let negative = one(
                builder,
                *block,
                Op::Compare(Compare::Lt, endpoint, zero),
                metadata,
            )?;
            guard_with_lane(builder, block, negative, bounds, Some(endpoint), metadata)?;
        }
        let len = self.item_count(builder, *block, source, cell, metadata)?;
        for (lhs, rhs) in [(end, start), (len, end)] {
            let outside = one(
                builder,
                *block,
                Op::Compare(Compare::Lt, lhs, rhs),
                metadata,
            )?;
            guard_pair(builder, block, outside, bounds, [start, end], metadata)?;
        }
        // Both endpoints are nonnegative and ordered.
        let mut count = one(builder, *block, Op::WrapSub(end, start), metadata)?;
        let mut start = start;
        if cell == Cell::Pair {
            // The span holds twice as many words as items, so neither wraps.
            for items in [&mut start, &mut count] {
                *items = one(builder, *block, Op::WrapAdd(*items, *items), metadata)?;
            }
        }
        let allocation = (allocate, refused);
        self.copy_range(
            builder, block, source, start, count, allocation, invalid, metadata,
        )
    }

    /// Copy `count` words from `start` on.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn copy_range(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        source: usize,
        start: ValueId,
        count: ValueId,
        (allocate, refused): (FunctionId, SiteId),
        invalid: SiteId,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        let output = self.allocate(builder, block, allocate, refused, count, metadata)?;
        self.counted_loop(
            builder,
            block,
            Extent::Owner(output),
            vec![],
            invalid,
            metadata,
            |this, builder, work, lane, _| {
                let input = this.value(source);
                let at = one(builder, *work, Op::WrapAdd(start, lane), metadata)?;
                in_bounds(builder, work, input, at, invalid, metadata)?;
                let value = one(builder, *work, Op::Load(input, at), metadata)?;
                let output = this.collection_owners[output].1;
                one(builder, *work, Op::Store(output, lane, value), metadata)?;
                Ok(vec![])
            },
        )?;
        Ok(self.collection_owners[output].1)
    }

    /// Count the kept items, allocate exactly, then copy them in order.
    #[allow(clippy::too_many_arguments)]
    fn filter(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        (source, cell): (usize, Cell),
        mask: usize,
        mismatch: SiteId,
        (allocate, refused): (FunctionId, SiteId),
        invalid: SiteId,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        let lengths = [
            one(builder, *block, Op::Len(self.value(mask)), metadata)?,
            self.item_count(builder, *block, source, cell, metadata)?,
        ];
        let differ = one(
            builder,
            *block,
            Op::Compare(Compare::Ne, lengths[0], lengths[1]),
            metadata,
        )?;
        guard_pair(builder, block, differ, mismatch, lengths, metadata)?;
        let zero = constant(builder, *block, 0, metadata)?;
        let kept = self.counted_loop(
            builder,
            block,
            Extent::Items(mask, Cell::Bool),
            vec![zero],
            invalid,
            metadata,
            |this, builder, work, lane, state| {
                // Mask words are zero or one, so the sum is at most the length.
                let keep = one(builder, *work, Op::Load(this.value(mask), lane), metadata)?;
                Ok(vec![one(
                    builder,
                    *work,
                    Op::WrapAdd(state[0], keep),
                    metadata,
                )?])
            },
        )?[0];
        let storage = (cell, allocate, refused);
        let output = self.allocate_items(builder, block, storage, kept, metadata)?;
        self.counted_loop(
            builder,
            block,
            Extent::Items(mask, Cell::Bool),
            vec![zero],
            invalid,
            metadata,
            |this, builder, work, lane, state| {
                let keep = one(builder, *work, Op::Load(this.value(mask), lane), metadata)?;
                let zero = constant(builder, *work, 0, metadata)?;
                let skip = one(
                    builder,
                    *work,
                    Op::Compare(Compare::Eq, keep, zero),
                    metadata,
                )?;
                let mut copy = builder.block(&[], metadata.clone())?;
                let next = builder.block(&[Type::I64], metadata.clone())?;
                builder.terminate(
                    *work,
                    Terminator::Branch(skip, Edge::new(next, [state[0]]), Edge::new(copy, [])),
                    metadata.clone(),
                )?;
                let input = this.value(source);
                let (from, to) = if cell == Cell::Pair {
                    let from = pair_offsets(builder, copy, lane, metadata)?;
                    let to = pair_offsets(builder, copy, state[0], metadata)?;
                    (from.to_vec(), to.to_vec())
                } else {
                    (vec![lane], vec![state[0]])
                };
                for (from, to) in from.into_iter().zip(to) {
                    in_bounds(builder, &mut copy, input, from, invalid, metadata)?;
                    let word = one(builder, copy, Op::Load(input, from), metadata)?;
                    this.store(builder, &mut copy, output, to, word, invalid, metadata)?;
                }
                let unit = constant(builder, copy, 1, metadata)?;
                let at = one(builder, copy, Op::WrapAdd(state[0], unit), metadata)?;
                builder.terminate(
                    copy,
                    Terminator::Jump(Edge::new(next, [at])),
                    metadata.clone(),
                )?;
                *work = next;
                Ok(builder.params(next)?.to_vec())
            },
        )?;
        Ok(self.collection_owners[output].1)
    }

    /// Evaluate a region that `static_part` admitted and return its Ints.
    /// The literal under an inner map is evaluated but never stored.
    fn part(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        range: std::ops::Range<usize>,
    ) -> Result<Vec<ValueId>, Error> {
        let plan = self.plan;
        let index = range.end - 1;
        match &plan.steps[index].op {
            ScalarOp::Collection(items) => {
                *block = self.region_steps(builder, *block, range.start..index)?;
                Ok(items.iter().map(|&item| self.value(item)).collect())
            }
            ScalarOp::Map { item, body, .. } => {
                let literal = part_literal(plan, index).expect("admitted part literal");
                let ScalarOp::Collection(items) = &plan.steps[literal].op else {
                    unreachable!("admitted part literal")
                };
                *block = self.region_steps(builder, *block, range.start..literal)?;
                *block = self.region_steps(builder, *block, literal + 1..body.steps.start)?;
                items
                    .iter()
                    .map(|&source| {
                        self.define(builder, *item, vec![self.value(source)]);
                        *block = self.region_steps(builder, *block, body.steps.clone())?;
                        Ok(self.value(body.result))
                    })
                    .collect()
            }
            ScalarOp::Ascribe(..) => self.part(builder, block, range.start..index),
            ScalarOp::Match(branch) => {
                let [bindings, body] = branch.blocks.as_slice() else {
                    unreachable!("admitted single-arm part")
                };
                *block = self.region_steps(builder, *block, range.start..bindings.steps.start)?;
                *block = self.region_steps(builder, *block, bindings.steps.clone())?;
                self.part(builder, block, body.steps.clone())
            }
            _ => unreachable!("admitted static part"),
        }
    }

    /// Build the concatenation of a nested value where the source builds its
    /// parts. Parts of static extent are stored in one pass. Otherwise
    /// measure every part in order, allocate once, then copy; a callback runs
    /// in both passes, so any failure surfaces in the first pass at the same
    /// item.
    pub(super) fn flatten(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        spec: Flatten<'_>,
    ) -> Result<ValueId, Error> {
        let metadata = self.steps[index].metadata.clone();
        let (allocate, site) = spec.allocation;
        let invalid = spec.invalid_cursor;
        let measure = |builder: &mut Builder<'_>, block: &mut BlockId, total, part| {
            let len = one(builder, *block, Op::Len(part), &metadata)?;
            let sum = builder.emit(*block, Op::Checked(Math::Add, total, len), metadata.clone())?;
            guard(builder, block, sum[1], site, &metadata)?;
            Ok::<_, Error>(sum[0])
        };
        let zero = constant(builder, *block, 0, &metadata)?;
        let total = match spec.producer {
            Producer::Items(items) => {
                let mut total = zero;
                for &item in items {
                    total = measure(builder, block, total, self.value(item))?;
                }
                total
            }
            Producer::Parts(map, extent) => {
                let count = self.item_count(builder, *block, map.source, map.cell, &metadata)?;
                scaled(builder, block, count, extent as i64, site, &metadata)?
            }
            Producer::Map(map) => self.counted_loop(
                builder,
                block,
                Extent::Items(map.source, map.cell),
                vec![zero],
                invalid,
                &metadata,
                |this, builder, work, lane, state| {
                    this.bind_item(builder, work, &map, lane, invalid, &metadata)?;
                    let total = state[0];
                    this.tail_sequence(
                        builder,
                        work,
                        map.body.steps.clone(),
                        map.body.result,
                        &metadata,
                        &mut |this, builder, block, part| {
                            Ok(vec![measure(builder, block, total, this.value(part))?])
                        },
                    )
                },
            )?[0],
        };
        let output = self.allocate(builder, block, allocate, site, total, &metadata)?;
        match spec.producer {
            Producer::Items(items) => {
                let mut at = zero;
                for &item in items {
                    at = self.copy_into(builder, block, item, output, at, invalid, &metadata)?;
                }
            }
            Producer::Parts(map, _) => {
                self.counted_loop(
                    builder,
                    block,
                    Extent::Items(map.source, map.cell),
                    vec![zero],
                    invalid,
                    &metadata,
                    |this, builder, work, lane, state| {
                        this.bind_item(builder, work, &map, lane, invalid, &metadata)?;
                        let mut at = state[0];
                        for value in this.part(builder, work, map.body.steps.clone())? {
                            this.store(builder, work, output, at, value, invalid, &metadata)?;
                            let unit = constant(builder, *work, 1, &metadata)?;
                            // The store proved at < len(output) <= i64::MAX.
                            at = one(builder, *work, Op::WrapAdd(at, unit), &metadata)?;
                        }
                        Ok(vec![at])
                    },
                )?;
            }
            Producer::Map(map) => {
                self.counted_loop(
                    builder,
                    block,
                    Extent::Items(map.source, map.cell),
                    vec![zero],
                    invalid,
                    &metadata,
                    |this, builder, work, lane, state| {
                        this.bind_item(builder, work, &map, lane, invalid, &metadata)?;
                        let at = state[0];
                        this.tail_sequence(
                            builder,
                            work,
                            map.body.steps.clone(),
                            map.body.result,
                            &metadata,
                            &mut |this, builder, block, part| {
                                let end = this.copy_into(
                                    builder, block, part, output, at, invalid, &metadata,
                                )?;
                                Ok(vec![end])
                            },
                        )
                    },
                )?;
            }
        }
        Ok(self.collection_owners[output].1)
    }
}

/// What a counted loop traverses.
#[derive(Clone, Copy)]
pub(super) enum Extent {
    Items(usize, Cell),
    Owner(usize),
    /// The items of a value that the loop leaves in place.
    Value(ValueId),
    Count(ValueId),
}

/// The word offsets of pair `lane`. Its span has at most i64::MAX words, so
/// a lane inside the span cannot wrap; each access still checks its offset.
fn pair_offsets(
    builder: &mut Builder<'_>,
    block: BlockId,
    lane: ValueId,
    metadata: &Metadata,
) -> Result<[ValueId; 2], Error> {
    let two = constant(builder, block, 2, metadata)?;
    let unit = constant(builder, block, 1, metadata)?;
    let first = one(builder, block, Op::WrapMul(lane, two), metadata)?;
    let second = one(builder, block, Op::WrapAdd(first, unit), metadata)?;
    Ok([first, second])
}

pub(super) fn scaled(
    builder: &mut Builder<'_>,
    block: &mut BlockId,
    count: ValueId,
    factor: i64,
    refused: SiteId,
    metadata: &Metadata,
) -> Result<ValueId, Error> {
    let factor = constant(builder, *block, factor, metadata)?;
    let words = builder.emit(
        *block,
        Op::Checked(Math::Mul, count, factor),
        metadata.clone(),
    )?;
    guard(builder, block, words[1], refused, metadata)?;
    Ok(words[0])
}

/// Establish both bounds of `at` for the storage checker.
pub(super) fn in_bounds(
    builder: &mut Builder<'_>,
    block: &mut BlockId,
    span: ValueId,
    at: ValueId,
    invalid: SiteId,
    metadata: &Metadata,
) -> Result<(), Error> {
    let zero = constant(builder, *block, 0, metadata)?;
    let negative = one(
        builder,
        *block,
        Op::Compare(Compare::Lt, at, zero),
        metadata,
    )?;
    guard(builder, block, negative, invalid, metadata)?;
    let len = one(builder, *block, Op::Len(span), metadata)?;
    let outside = one(builder, *block, Op::Compare(Compare::Ge, at, len), metadata)?;
    guard(builder, block, outside, invalid, metadata)
}

pub(super) fn guard_pair(
    builder: &mut Builder<'_>,
    block: &mut BlockId,
    bad: ValueId,
    site: SiteId,
    lanes: [ValueId; 2],
    metadata: &Metadata,
) -> Result<(), Error> {
    guard_lanes(builder, block, bad, site, lanes.into(), metadata)
}

/// Fail with every lane that the diagnostic of the site names.
pub(super) fn guard_lanes(
    builder: &mut Builder<'_>,
    block: &mut BlockId,
    bad: ValueId,
    site: SiteId,
    lanes: Vec<ValueId>,
    metadata: &Metadata,
) -> Result<(), Error> {
    if let Some(target) = builder.redirected() {
        return leave(builder, block, bad, target, metadata);
    }
    let failure = builder.block(&[], Metadata::default())?;
    let next = builder.block(&[], Metadata::default())?;
    builder.terminate(
        *block,
        Terminator::Branch(bad, Edge::new(failure, []), Edge::new(next, [])),
        metadata.clone(),
    )?;
    builder.terminate(
        failure,
        Terminator::FailLanes { site, lanes },
        metadata.clone(),
    )?;
    *block = next;
    Ok(())
}

fn constant(
    builder: &mut Builder<'_>,
    block: BlockId,
    value: i64,
    metadata: &Metadata,
) -> Result<ValueId, Error> {
    one(builder, block, Op::Const(Constant::I64(value)), metadata)
}

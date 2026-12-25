use super::aggregate::{Emit, Shape, result_types};
use super::aggregate_calls::Call;
use super::aggregate_publish;
use super::shared::Calls;
use super::{
    BinaryOp, Block, Nanoseconds, Operation, Plan, Prepared, Warn, extents::Check, sequence, text,
    uses::Point,
};
use crate::native_ssa::builder::Builder;
use crate::native_ssa::snapshot::Collectors;
use crate::native_ssa::{
    BlockId, Compare, Constant, Edge, Error, Math, Metadata, Op, SiteId, Terminator, Type, ValueId,
    storage::cleanup::ScopeEnds,
};
use crate::products::Layout;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

mod aggregates;
mod byte_values;
mod codecs;
mod comparisons;
mod concurrency;
mod effects;
mod elementwise;
mod extents;
mod joined;
mod joins;
#[cfg(test)]
pub(super) use joins::MISS_HOLDS;
mod matrices;
mod moves;
mod rows;
mod rune_ids;
mod segments;
mod sequences;
mod shared_calls;
mod sorting;
mod table;
mod values;

#[derive(Clone, Copy)]
pub(super) enum Publication<'a> {
    Text(text::Publication),
    /// Transfer or copy each span lane of the listed result types.
    Sequence(sequence::Publication, &'a [Type]),
    Aggregate(
        text::Publication,
        &'a aggregate_publish::Publication,
        &'a BTreeSet<ValueId>,
    ),
}

impl Publication<'_> {
    fn emit(
        self,
        builder: &mut Builder<'_>,
        mut block: BlockId,
        mut values: Vec<ValueId>,
        metadata: &Metadata,
    ) -> Result<(), Error> {
        match self {
            Self::Aggregate(copy, plan, taken) => {
                plan.emit(copy, builder, block, &values, taken, metadata)
            }
            Self::Text(copy) => {
                values[0] = copy.emit(builder, &mut block, values[0], metadata)?;
                builder.terminate(block, Terminator::Return(values), metadata.clone())
            }
            Self::Sequence(copy, types) => {
                for (value, ty) in values
                    .iter_mut()
                    .zip(types)
                    .filter(|(_, ty)| copy.copies(**ty))
                {
                    *value = copy.emit(builder, &mut block, *value, *ty, metadata)?;
                }
                builder.terminate(block, Terminator::Return(values), metadata.clone())
            }
        }
    }
}

#[derive(Clone)]
enum ResultBoundary<'a> {
    Join(joins::Join, &'a Shape),
    Publish(Publication<'a>, &'a Shape),
}

pub(super) fn check_input_tags(
    builder: &mut Builder<'_>,
    mut block: BlockId,
    tags: &[(usize, usize)],
    failure: SiteId,
    metadata: &Metadata,
) -> Result<BlockId, Error> {
    let params = builder.params(block)?.to_vec();
    for &(lane, tag) in tags {
        let expected = one(
            builder,
            block,
            Op::Const(Constant::I64(tag as i64)),
            metadata,
        )?;
        let wrong = one(
            builder,
            block,
            Op::Compare(Compare::Ne, params[lane], expected),
            metadata,
        )?;
        guard(builder, &mut block, wrong, failure, metadata)?;
    }
    Ok(block)
}

pub(super) struct Lowering<'a> {
    plan: &'a Plan,
    steps: &'a [Prepared<'a>],
    inputs: &'a [Shape],
    params: Vec<Vec<ValueId>>,
    slots: Vec<Option<Vec<ValueId>>>,
    boundary: Option<ResultBoundary<'a>>,
    /// The captured values, in the function of a task, a body or a release.
    task: Option<ValueId>,
    calls: &'a BTreeMap<usize, Call>,
    outlined: Option<usize>,
    /// Bodies that are a function of their own, and the one that this is.
    shared: Option<&'a Calls>,
    /// The bodies that are lowered here although `shared` has them.
    expanded: Vec<Range<usize>>,
    text_presence: Vec<Option<ValueId>>,
    snapshots: Option<&'a Collectors>,
    /// Live owners in acquisition order; loops and joins rebind them.
    collection_owners: Vec<(Type, ValueId)>,
    scope_ends: ScopeEnds,
    /// Set in the profile of collections with String or Rune fields.
    rows: Option<super::rows::Access>,
    layouts: Option<&'a super::layouts::Table>,
    ownership: joins::Ownership<'a>,
    /// What every return of the entry compares, and how many did.
    result_checks: &'a [Check],
    returns: std::cell::Cell<usize>,
    /// The steps whose comparisons were written.
    checked: BTreeSet<usize>,
    joined: joined::State,
}

impl<'a> Lowering<'a> {
    pub(super) fn new(
        plan: &'a Plan,
        steps: &'a [Prepared<'a>],
        inputs: &'a [Shape],
        calls: &'a BTreeMap<usize, Call>,
        mut params: &[ValueId],
    ) -> Self {
        let mut slots = vec![None; plan.slots.len()];
        let params: Vec<_> = inputs
            .iter()
            .map(|shape| {
                let (values, rest) = params.split_at(shape.width());
                params = rest;
                values.to_vec()
            })
            .collect();
        slots[0] = params.first().cloned();
        Self {
            plan,
            steps,
            inputs,
            params,
            slots,
            boundary: None,
            task: None,
            calls,
            outlined: None,
            shared: None,
            expanded: vec![],
            text_presence: vec![None; plan.slots.len()],
            snapshots: None,
            collection_owners: vec![],
            scope_ends: ScopeEnds::new(),
            rows: None,
            layouts: None,
            ownership: Default::default(),
            result_checks: &[],
            returns: Default::default(),
            checked: BTreeSet::new(),
            joined: Default::default(),
        }
    }

    pub(super) fn captured(
        plan: &'a Plan,
        steps: &'a [Prepared<'a>],
        inputs: &'a [Shape],
        calls: &'a BTreeMap<usize, Call>,
        outlined: usize,
        captures: &[usize],
        mut values: &[ValueId],
    ) -> Self {
        let mut slots = vec![None; plan.slots.len()];
        for &slot in captures {
            let width = Self::slot_shape(inputs, steps, slot).width();
            let (captured, rest) = values.split_at(width);
            slots[slot] = Some(captured.to_vec());
            values = rest;
        }
        Self {
            plan,
            steps,
            inputs,
            calls,
            outlined: Some(outlined),
            shared: None,
            expanded: vec![],
            params: vec![],
            slots,
            boundary: None,
            task: None,
            text_presence: vec![None; plan.slots.len()],
            snapshots: None,
            collection_owners: vec![],
            scope_ends: ScopeEnds::new(),
            rows: None,
            layouts: None,
            ownership: Default::default(),
            result_checks: &[],
            returns: Default::default(),
            checked: BTreeSet::new(),
            joined: Default::default(),
        }
    }

    /// The body of a spawned task, which gets only the invocation context.
    pub(super) fn task(
        plan: &'a Plan,
        steps: &'a [Prepared<'a>],
        inputs: &'a [Shape],
        calls: &'a BTreeMap<usize, Call>,
        context: ValueId,
    ) -> Self {
        let mut lowering = Self::new(plan, steps, &[], calls, &[]);
        lowering.inputs = inputs;
        lowering.params = vec![vec![]; plan.inputs.len()];
        lowering.params.push(vec![context]);
        lowering
    }

    pub(super) fn enable_shared(&mut self, shared: &'a Calls) {
        self.shared = Some(shared);
    }

    /// Compare the declared extents of the result before each return.
    pub(super) fn check_results(&mut self, checks: &'a [Check]) {
        self.result_checks = checks;
    }

    /// The returns and the steps whose comparisons were written.
    pub(super) fn written(self) -> (usize, BTreeSet<usize>) {
        (self.returns.get(), self.checked)
    }

    pub(super) fn enable_snapshots(
        &mut self,
        builder: &mut Builder<'_>,
        entry: BlockId,
        collectors: &'a Collectors,
        metadata: &Metadata,
    ) -> Result<(), Error> {
        self.snapshots = Some(collectors);
        if let Some(first) = self.slots[0].as_deref() {
            self.snapshot(builder, entry, 0, first[0], metadata)?;
        }
        Ok(())
    }

    fn snapshot(
        &self,
        builder: &mut Builder<'_>,
        block: BlockId,
        slot: usize,
        value: ValueId,
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let Shape::Leaf(ty) = self.shape(slot) else {
            unreachable!("primitive snapshot slot")
        };
        let mut location = metadata.clone();
        location.reason = Some("snapshot after successful evaluation".into());
        let index = one(
            builder,
            block,
            Op::Const(Constant::I64(slot as i64)),
            &location,
        )?;
        builder.emit(
            block,
            Op::Call(self.snapshots.unwrap().get(*ty), vec![index, value]),
            location,
        )?;
        Ok(())
    }

    pub(super) fn function(
        &mut self,
        builder: &mut Builder<'_>,
        start: BlockId,
        range: Range<usize>,
        results: &'a Layout<(usize, Shape)>,
        metadata: Metadata,
        aggregates: bool,
        publication: Option<Publication<'a>>,
    ) -> Result<(), Error> {
        let end = if aggregates && let Some((_, shape @ Shape::Tagged(_))) = results.leaf() {
            if self.plan.steps[range.clone()]
                .iter()
                .any(|step| matches!(step.op, super::ScalarOp::Sum(super::super::Sum::Propagate)))
            {
                if let Some(publication) = publication {
                    self.boundary = Some(ResultBoundary::Publish(publication, shape));
                    None
                } else {
                    let exit = self.begin_join(builder, result_types(results), None, &metadata)?;
                    self.boundary = Some(ResultBoundary::Join(exit.clone(), shape));
                    Some(exit)
                }
            } else {
                None
            }
        } else {
            None
        };
        // Publish each tail arm while its owners are still live on that path.
        let tail_publication = match publication {
            Some(Publication::Aggregate(_, _, taken)) => !taken.is_empty(),
            Some(Publication::Sequence(..)) => true,
            _ => false,
        };
        if end.is_none()
            && tail_publication
            && let Some((slot, dest)) = results.leaf()
            && *slot == range.end
            && range.end > range.start
        {
            let index = slot - 1;
            let op = &self.plan.steps[index].op;
            let publish = |lowering: &mut Self, builder: &mut Builder<'_>, end, value, _| {
                let values = lowering.widen(builder, end, value, dest, &metadata)?;
                lowering.finish_return(builder, end, values, publication, &metadata)
            };
            match op {
                super::ScalarOp::Match(branch) => {
                    let block = self.region_steps(
                        builder,
                        start,
                        range.start..branch.blocks[0].steps.start,
                    )?;
                    return self.match_arms(builder, block, index, branch, publish);
                }
                super::ScalarOp::Select { arms, lazy: true } => {
                    let block =
                        self.region_steps(builder, start, range.start..arms[0].steps.start)?;
                    return self.select_arms(builder, block, index, arms, true, publish);
                }
                _ => (),
            }
        }
        let mut block = self.region_steps(builder, start, range)?;
        let mut flattened = Vec::new();
        results.try_map(&mut |(slot, dest)| {
            flattened.extend(self.widen(builder, block, *slot, dest, &metadata)?);
            Ok(())
        })?;
        if let Some(exit) = end {
            self.enter_join(builder, block, &exit, flattened, None, &metadata)?;
            block = exit.block;
            flattened = self.finish_join(builder, exit)?;
        }
        self.finish_return(builder, block, flattened, publication, &metadata)
    }

    fn finish_return(
        &self,
        builder: &mut Builder<'_>,
        mut block: BlockId,
        values: Vec<ValueId>,
        publication: Option<Publication<'a>>,
        metadata: &Metadata,
    ) -> Result<(), Error> {
        if !self.result_checks.is_empty() {
            let lanes = values.iter().copied().enumerate().collect();
            for check in self.result_checks {
                self.compare(builder, &mut block, check, &check.parts, &lanes, metadata)?;
            }
            self.returns.set(self.returns.get() + 1);
        }
        match publication {
            Some(Publication::Sequence(copy, types)) => {
                self.publish_spans(builder, block, values, copy, types, metadata)
            }
            // The helper already produced an independent text owner.
            Some(Publication::Text(_))
                if self
                    .collection_owners
                    .iter()
                    .any(|&(_, owner)| Some(owner) == values.first().copied()) =>
            {
                builder.terminate(block, Terminator::Return(values), metadata.clone())
            }
            Some(publication) => publication.emit(builder, block, values, metadata),
            None => builder.terminate(block, Terminator::Return(values), metadata.clone()),
        }
    }

    pub(super) fn region_steps(
        &mut self,
        builder: &mut Builder<'_>,
        block: BlockId,
        range: Range<usize>,
    ) -> Result<BlockId, Error> {
        let statements = self.statements_of(&range);
        self.statements(builder, block, range, &statements)
    }

    /// The steps of a region that are not inside another one of them.
    pub(super) fn statements_of(&self, range: &Range<usize>) -> Vec<usize> {
        let mut statements = Vec::new();
        let mut end = range.end;
        while end > range.start {
            let index = end - 1;
            statements.push(index);
            if let Some(call) = self.shared_at(index, range) {
                end = call.steps.start;
                continue;
            }
            end = self.closure_at(index, range).map_or_else(
                || {
                    self.plan.steps[index]
                        .op
                        .first_nested_step()
                        .unwrap_or(index)
                },
                |call| call.body.steps.start,
            );
        }
        statements.reverse();
        statements
    }

    /// Lower statements of a region, in order.
    fn statements(
        &mut self,
        builder: &mut Builder<'_>,
        mut block: BlockId,
        range: Range<usize>,
        statements: &[usize],
    ) -> Result<BlockId, Error> {
        let mut next = 0;
        while let Some(&index) = statements.get(next) {
            if let Some(group) = self.joined_loops(&statements[next..], &range) {
                let members = &statements[next..next + group.length];
                next += group.length;
                block = self.join_loops(builder, block, group, members)?;
                continue;
            }
            next += 1;
            if let Some(values) = self.joined.read(index) {
                self.define(builder, index + 1, values);
                continue;
            }
            if let Some(call) = self.closure_at(index, &range) {
                let values = self.outlined_call(builder, &mut block, index, call)?;
                self.define(builder, index + 1, values);
                continue;
            }
            if let Some(call) = self.shared_at(index, &range) {
                block = self.call_or_expand(builder, block, call)?;
                continue;
            }
            if let Some((control, failure)) = self.steps[index].meter {
                self.meter_step(builder, &mut block, index, control, failure)?;
            }
            self.check_step(builder, &mut block, index)?;
            let steps = self.steps;
            let values = match steps[index].op {
                Operation::Value(ref op) => self.general(builder, &mut block, index, op)?,
                Operation::Argument(argument) => self.params[argument].clone(),
                Operation::Select { arms, lazy } => {
                    self.select(builder, &mut block, index, arms, lazy)?
                }
                Operation::Aggregate => self.aggregate(builder, &mut block, index)?,
                Operation::Effect(op) => self.effect(builder, &mut block, index, op)?,
                Operation::Task(ref op) => self.concurrency(builder, &mut block, index, op)?,
                Operation::Contract { predicate, .. } => {
                    block = self.region_steps(builder, block, predicate.steps.clone())?;
                    let Prepared {
                        metadata, failure, ..
                    } = &self.steps[index];
                    let holds = self.value(predicate.result);
                    let no = one(builder, block, Op::Const(Constant::Bool(false)), metadata)?;
                    let broken = one(
                        builder,
                        block,
                        Op::Compare(Compare::Eq, holds, no),
                        metadata,
                    )?;
                    let site = failure.expect("contract failure site");
                    guard(builder, &mut block, broken, site, metadata)?;
                    vec![]
                }
                Operation::Table(op) => self.table(builder, &mut block, index, op)?,
                Operation::Rows(op) => self.rows(builder, &mut block, index, op)?,
                Operation::Literal(text) => {
                    let metadata = &self.steps[index].metadata;
                    vec![one(builder, block, Op::Text(text.into()), metadata)?]
                }
                Operation::BytesLiteral(bytes) => {
                    let metadata = &self.steps[index].metadata;
                    vec![one(builder, block, Op::Bytes(bytes.into()), metadata)?]
                }
                Operation::Sequence(sequence::Operation::CallbackInput) => continue,
                Operation::Sequence(op) => vec![self.sequence(builder, &mut block, index, op)?],
                Operation::Text(text::Operation::Elided) => continue,
                Operation::Text(op) => vec![text::emit_op(
                    op,
                    self,
                    builder,
                    &mut block,
                    text::Location {
                        source: self.plan.steps[index].src,
                        destination: index + 1,
                        metadata: &self.steps[index].metadata,
                    },
                )?],
                _ => vec![self.step(builder, &mut block, index)?],
            };
            if self.snapshots.is_some() {
                self.snapshot(
                    builder,
                    block,
                    index + 1,
                    values[0],
                    &self.steps[index].metadata,
                )?;
            }
            self.define(builder, index + 1, values);
        }
        Ok(block)
    }

    fn closure_at(&self, index: usize, range: &Range<usize>) -> Option<&'a Call> {
        self.calls.get(&index).filter(|call| {
            call.environment_words.is_some()
                && self.outlined != Some(index)
                && call.body.steps.start >= range.start
        })
    }

    fn outlined_call(
        &self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        call: &Call,
    ) -> Result<Vec<ValueId>, Error> {
        let args = call
            .captures
            .iter()
            .flat_map(|&slot| self.values(slot))
            .copied()
            .collect();
        let prepared = &self.steps[index];
        let success = builder.block(&prepared.shape.types(), prepared.metadata.clone())?;
        builder.terminate(
            *block,
            Terminator::TryCall {
                callee: call.callee,
                args,
                success,
                cleanup: None,
                sites: None,
            },
            prepared.metadata.clone(),
        )?;
        *block = success;
        Ok(builder.params(success)?.to_vec())
    }

    pub(super) fn values(&self, slot: usize) -> &[ValueId] {
        self.slots[slot]
            .as_deref()
            .expect("typed region defines the source slot")
    }

    pub(super) fn value(&self, slot: usize) -> ValueId {
        self.values(slot)[0]
    }

    fn shape(&self, slot: usize) -> &'a Shape {
        Self::slot_shape(self.inputs, self.steps, slot)
    }

    pub(super) fn slot_shape(
        inputs: &'a [Shape],
        steps: &'a [Prepared<'a>],
        slot: usize,
    ) -> &'a Shape {
        if slot == 0 {
            &inputs[0]
        } else {
            &steps[slot - 1].shape
        }
    }

    fn widen(
        &self,
        builder: &mut Builder<'_>,
        block: BlockId,
        slot: usize,
        dest: &Shape,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        Emit {
            builder,
            block,
            metadata,
        }
        .widen(self.shape(slot), dest, self.values(slot))
    }

    fn step(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
    ) -> Result<ValueId, Error> {
        let step = &self.steps[index];
        let source = self.plan.steps[index].src;
        let metadata = &step.metadata;
        let emit = |builder: &mut Builder<'_>, block, op| one(builder, block, op, metadata);
        match step.op {
            Operation::Argument(_)
            | Operation::Select { .. }
            | Operation::Aggregate
            | Operation::Sequence(_)
            | Operation::Table(_)
            | Operation::Rows(_)
            | Operation::Value(_)
            | Operation::Literal(_)
            | Operation::BytesLiteral(_)
            | Operation::Effect(_)
            | Operation::Task(_)
            | Operation::Contract { .. }
            | Operation::Text(_) => {
                unreachable!("handled by the region lowering")
            }
            Operation::Constant(value) => emit(builder, *block, Op::Const(value)),
            Operation::Alias => Ok(self.value(source)),
            Operation::I64ToF64 => emit(builder, *block, Op::I64ToF64(self.value(source))),
            Operation::I64ToF32 => emit(builder, *block, Op::I64ToF32(self.value(source))),
            Operation::F32ToF64 => emit(builder, *block, Op::F32ToF64(self.value(source))),
            Operation::F64ToF32 => {
                let op = Op::CheckedF64ToF32(self.value(source));
                checked_op(builder, block, op, step)
            }
            Operation::FloatToI64 => {
                let op = Op::CheckedFloatToI64(self.value(source));
                checked_op(builder, block, op, step)
            }
            Operation::Sqrt => {
                let op = Op::CheckedSqrt(self.value(source));
                checked_op(builder, block, op, step)
            }
            Operation::Not => {
                let no = emit(builder, *block, Op::Const(Constant::Bool(false)))?;
                emit(
                    builder,
                    *block,
                    Op::Compare(Compare::Eq, self.value(source), no),
                )
            }
            Operation::Negate(ty, _) => {
                // A negative zero minuend implements unary minus even for
                // signed zeros: -0 - (+0) is -0; -0 - (-0) is +0.
                let zero = emit(
                    builder,
                    *block,
                    Op::Const(if ty == Type::I64 {
                        Constant::I64(0)
                    } else if ty == Type::F32 {
                        Constant::F32((-0.0_f32).to_bits())
                    } else {
                        Constant::F64((-0.0_f64).to_bits())
                    }),
                )?;
                checked(builder, block, Math::Sub, [zero, self.value(source)], step)
            }
            Operation::Nanoseconds(op, rhs) => {
                let rhs = match rhs {
                    Nanoseconds::Slot(slot) => self.value(slot),
                    Nanoseconds::Unit(unit) => {
                        emit(builder, *block, Op::Const(Constant::I64(unit)))?
                    }
                };
                checked(builder, block, op, [self.value(source), rhs], step)
            }
            Operation::Binary {
                rhs,
                op: BinaryOp::Compare(compare),
            } => emit(
                builder,
                *block,
                Op::Compare(compare, self.value(source), self.value(rhs)),
            ),
            Operation::Binary {
                rhs,
                op:
                    BinaryOp::Math {
                        op,
                        ty,
                        promote,
                        narrow,
                        ..
                    },
            } => {
                let mut args = [self.value(source), self.value(rhs)];
                for (arg, promote) in args.iter_mut().zip(promote) {
                    if promote {
                        if let Some(warn) = &step.warn {
                            let large = inexact(builder, *block, *arg, metadata)?;
                            report_inexact(builder, block, warn, *arg, large, metadata)?;
                        }
                        *arg = emit(builder, *block, from_int(ty, *arg))?;
                    }
                }
                if let Some(site) = step.divide_by_zero {
                    let zero = emit(
                        builder,
                        *block,
                        Op::Const(match ty {
                            Type::I64 => Constant::I64(0),
                            Type::F32 => Constant::F32(0),
                            Type::F64 => Constant::F64(0),
                            _ => unreachable!("typed division"),
                        }),
                    )?;
                    let bad = emit(builder, *block, Op::Compare(Compare::Eq, args[1], zero))?;
                    guard(builder, block, bad, site, metadata)?;
                }
                let value = checked(builder, block, op, args, step)?;
                if narrow && let Some(site) = step.failure {
                    guard_u8(builder, block, value, site, None, metadata)?;
                }
                Ok(value)
            }
            Operation::ShortCircuit { parts, continue_on } => self.short_circuit(
                builder,
                block,
                self.value(source),
                parts,
                continue_on,
                metadata,
            ),
            Operation::Call {
                callee,
                args,
                result,
                can_fail,
            } => {
                let args = args.iter().map(|&slot| self.value(slot)).collect();
                if !can_fail {
                    return emit(builder, *block, Op::Call(callee, args));
                }
                let success = builder.block(&[result], metadata.clone())?;
                builder.terminate(
                    *block,
                    Terminator::TryCall {
                        callee,
                        args,
                        success,
                        cleanup: None,
                        sites: None,
                    },
                    metadata.clone(),
                )?;
                *block = success;
                Ok(builder.params(success)?[0])
            }
        }
    }

    pub(super) fn set_text_presence(&mut self, slot: usize, presence: ValueId) {
        self.text_presence[slot] = Some(presence);
    }

    pub(super) fn text_presence(&self, slot: usize) -> ValueId {
        self.text_presence[slot].expect("typed byte slice defines presence")
    }

    fn select(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        arms: &[Block; 2],
        lazy: bool,
    ) -> Result<Vec<ValueId>, Error> {
        let metadata = &self.steps[index].metadata;
        let shape = &self.steps[index].shape;
        let condition = self.value(self.plan.steps[index].src);
        if !lazy && self.steps[index].join.is_none() {
            let [yes, no] = arms;
            let yes = self.widen(builder, *block, yes.result, shape, metadata)?;
            let no = self.widen(builder, *block, no.result, shape, metadata)?;
            return yes
                .into_iter()
                .zip(no)
                .map(|(yes, no)| one(builder, *block, Op::Select(condition, yes, no), metadata))
                .collect();
        }
        let copy = self.steps[index].join;
        let join = self
            .begin_join(builder, shape.types(), copy, metadata)?
            .lending();
        self.select_arms(
            builder,
            *block,
            index,
            arms,
            lazy,
            |lowering, builder, end, slot, at| {
                let result = lowering.widen(builder, end, slot, shape, metadata)?;
                lowering.enter_join(builder, end, &join, result, at, metadata)
            },
        )?;
        *block = join.block;
        self.finish_join(builder, join)
    }

    /// Run each selected arm and hand its result to `finish`. A strict
    /// selection has already evaluated both arms.
    fn select_arms(
        &mut self,
        builder: &mut Builder<'_>,
        block: BlockId,
        index: usize,
        arms: &[Block; 2],
        lazy: bool,
        mut finish: impl FnMut(
            &mut Self,
            &mut Builder<'_>,
            BlockId,
            usize,
            Option<Point>,
        ) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let metadata = &self.steps[index].metadata;
        let condition = self.value(self.plan.steps[index].src);
        let yes = builder.block(&[], metadata.clone())?;
        let no = builder.block(&[], metadata.clone())?;
        builder.terminate(
            block,
            Terminator::Branch(condition, Edge::new(yes, []), Edge::new(no, [])),
            metadata.clone(),
        )?;
        let owners = self.collection_owners.clone();
        for (which, (arm, entry)) in arms.iter().zip([yes, no]).enumerate() {
            let (end, at) = if lazy {
                let end = self.region_steps(builder, entry, arm.steps.clone())?;
                (end, self.region_end(index, which))
            } else {
                (entry, self.after(index))
            };
            finish(self, builder, end, arm.result, at)?;
            self.restore_collection_owners(&owners);
        }
        Ok(())
    }

    // Logical operators and comparison chains both run the rest of the
    // expression only while the preceding result matches `continue_on`.
    fn short_circuit(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        mut condition: ValueId,
        parts: &[Block],
        continue_on: bool,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        let join = builder.block(&[Type::BOOL], metadata.clone())?;
        // Every way out leaves the owners as they were.
        let owners = self.collection_owners.len();
        let floor = self.hold(owners);
        for part in parts {
            let entry = builder.block(&[], Metadata::default())?;
            let next = Edge::new(entry, []);
            let stop = Edge::new(join, [condition]);
            let (yes, no) = if continue_on {
                (next, stop)
            } else {
                (stop, next)
            };
            builder.terminate(
                *block,
                Terminator::Branch(condition, yes, no),
                metadata.clone(),
            )?;
            *block = self.region_steps(builder, entry, part.steps.clone())?;
            condition = self.value(part.result);
            self.end_scope(*block, owners, &[]);
        }
        self.unhold(floor);
        let stop = Edge::new(join, [condition]);
        builder.terminate(*block, Terminator::Jump(stop), metadata.clone())?;
        *block = join;
        Ok(builder.params(join)?[0])
    }
}

fn one(
    builder: &mut Builder<'_>,
    block: BlockId,
    op: Op,
    metadata: &Metadata,
) -> Result<ValueId, Error> {
    Ok(builder.emit(block, op, metadata.clone())?[0])
}

/// Convert an Int operand to the type of its operation.
fn from_int(ty: Type, value: ValueId) -> Op {
    match ty {
        Type::F32 => Op::I64ToF32(value),
        _ => Op::I64ToF64(value),
    }
}

/// Whether converting an Int to F64 may lose precision.
fn inexact(
    builder: &mut Builder<'_>,
    block: BlockId,
    value: ValueId,
    metadata: &Metadata,
) -> Result<ValueId, Error> {
    const LIMIT: i64 = 1 << 53;
    let mut bound = |compare, bound| {
        let bound = one(builder, block, Op::Const(Constant::I64(bound)), metadata)?;
        one(builder, block, Op::Compare(compare, value, bound), metadata)
    };
    let below = bound(Compare::Lt, -LIMIT)?;
    let above = bound(Compare::Gt, LIMIT)?;
    one(builder, block, Op::Select(below, below, above), metadata)
}

/// Report an Int if it is `large`.
fn report_inexact(
    builder: &mut Builder<'_>,
    block: &mut BlockId,
    (warn, place): &Warn,
    value: ValueId,
    large: ValueId,
    metadata: &Metadata,
) -> Result<(), Error> {
    let report = builder.block(&[], Metadata::default())?;
    let next = builder.block(&[], Metadata::default())?;
    builder.terminate(
        *block,
        Terminator::Branch(large, Edge::new(report, []), Edge::new(next, [])),
        metadata.clone(),
    )?;
    let place = one(builder, report, Op::Text(place.clone()), metadata)?;
    builder.emit(
        report,
        Op::Call(*warn, vec![place, value]),
        metadata.clone(),
    )?;
    builder.terminate(
        report,
        Terminator::Jump(Edge::new(next, [])),
        metadata.clone(),
    )?;
    *block = next;
    Ok(())
}

fn checked(
    builder: &mut Builder<'_>,
    block: &mut BlockId,
    op: Math,
    [lhs, rhs]: [ValueId; 2],
    step: &Prepared<'_>,
) -> Result<ValueId, Error> {
    checked_op(builder, block, Op::Checked(op, lhs, rhs), step)
}

/// Emit an operation with a failure flag, and fail the step if it is set.
fn checked_op(
    builder: &mut Builder<'_>,
    block: &mut BlockId,
    op: Op,
    step: &Prepared<'_>,
) -> Result<ValueId, Error> {
    let values = builder.emit(*block, op, step.metadata.clone())?;
    if let Some(site) = step.failure {
        guard(builder, block, values[1], site, &step.metadata)?;
    }
    Ok(values[0])
}

pub(super) fn guard(
    builder: &mut Builder<'_>,
    block: &mut BlockId,
    bad: ValueId,
    site: SiteId,
    metadata: &Metadata,
) -> Result<(), Error> {
    guard_with_lane(builder, block, bad, site, None, metadata)
}

/// Fail unless `value` is in the range of a U8.
fn guard_u8(
    builder: &mut Builder<'_>,
    block: &mut BlockId,
    value: ValueId,
    site: SiteId,
    lane: Option<ValueId>,
    metadata: &Metadata,
) -> Result<(), Error> {
    let (min, max) = super::super::runtime::U8_RANGE;
    for (compare, bound) in [(Compare::Lt, min), (Compare::Gt, max)] {
        let bound = one(builder, *block, Op::Const(Constant::I64(bound)), metadata)?;
        let bad = one(
            builder,
            *block,
            Op::Compare(compare, value, bound),
            metadata,
        )?;
        guard_with_lane(builder, block, bad, site, lane, metadata)?;
    }
    Ok(())
}

fn guard_with_lane(
    builder: &mut Builder<'_>,
    block: &mut BlockId,
    bad: ValueId,
    site: SiteId,
    lane: Option<ValueId>,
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
    builder.terminate(failure, Terminator::Fail { site, lane }, metadata.clone())?;
    *block = next;
    Ok(())
}

/// Go to `target` if a check fails.
fn leave(
    builder: &mut Builder<'_>,
    block: &mut BlockId,
    bad: ValueId,
    target: BlockId,
    metadata: &Metadata,
) -> Result<(), Error> {
    let next = builder.block(&[], Metadata::default())?;
    let term = Terminator::Branch(bad, Edge::new(target, []), Edge::new(next, []));
    builder.terminate(*block, term, metadata.clone())?;
    *block = next;
    Ok(())
}

/// Whether a buffer is known to be empty where it is defined.
pub(super) fn is_empty(builder: &Builder<'_>, value: ValueId) -> bool {
    match builder.definition(value) {
        Some((Op::EmptyText | Op::EmptySpan | Op::EmptyRows | Op::EmptyBytes, _)) => true,
        Some((Op::Text(text), _)) => text.is_empty(),
        Some((Op::Bytes(bytes), _)) => bytes.is_empty(),
        _ => false,
    }
}

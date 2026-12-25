//! Consecutive loops over the same items, written as one loop (bn-2oub0).
//!
//! `map`, `scan`, `filter`, `fold` and the bytes of a `Bytes` join when each
//! reads the items of the first source or of an earlier loop of the group, one
//! by one. A sequence between them is stored only if something else reads it.
//!
//! The separate loops finish one after the other, so the first failure in the
//! joined loop may not be the one to report. Any failure there leaves for the
//! separate loops, which find the right one: a check that fails in the joined
//! loop fails in them too, unless an earlier one does. The bodies have no
//! effects, so nothing shows that they ran before.
use super::super::readers::Readers;
use super::super::{Block, Prepared, byte_values, rows, scalar_type, sequence, values};
use super::sequences::Extent;
use super::{BinaryOp, Builder, Lowering, Operation, one};
use crate::composite::scalars::{Kind, ScalarOp, flow, native_ssa::sequence::Cell, runtime::Unary};
use crate::native_ssa::{
    BlockId, Constant, Edge, Error, FunctionId, Location, Math, Op, Problem, SiteId, Terminator,
    ValueId,
};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::rc::Rc;

/// Bodies are written twice, so bound what a group may repeat.
const MAX_STEPS: usize = 128;

#[derive(Default)]
pub(super) struct State {
    /// Set while the separate loops of a group are written.
    separate: bool,
    /// Set while the joined loop is written.
    pub(super) inside: bool,
    /// Steps that read a sequence of the group at the current item.
    reads: BTreeMap<usize, usize>,
    /// The current item of each sequence of the group.
    current: BTreeMap<usize, Vec<ValueId>>,
    readers: Option<Rc<Readers>>,
}

impl State {
    /// The value of a step that reads the current item of a sequence.
    pub(super) fn read(&self, step: usize) -> Option<Vec<ValueId>> {
        Some(self.current[self.reads.get(&step)?].clone())
    }
}

#[derive(Clone, Copy)]
enum Stage<'a> {
    Bytes {
        get: FunctionId,
    },
    /// Another name for an earlier sequence, from a declared type.
    Same,
    Loop(sequence::Loop<'a>),
    Filter {
        mask: usize,
        allocation: (FunctionId, SiteId),
        invalid: SiteId,
    },
}

struct Member<'a> {
    step: usize,
    source: usize,
    stage: Stage<'a>,
    /// Whether item `i` is `i`.
    counts: bool,
    /// Whether something outside the group reads the sequence.
    stored: bool,
}

impl Member<'_> {
    /// Whether the joined loop carries a word for it.
    fn carries(&self) -> bool {
        match self.stage {
            Stage::Bytes { .. } | Stage::Same => false,
            Stage::Loop(spec) => spec.state.is_some() && !self.counts,
            Stage::Filter { .. } => self.stored,
        }
    }
}

pub(super) struct Group<'a> {
    /// Its number of statements.
    pub(super) length: usize,
    /// Constants between the loops.
    constants: Vec<usize>,
    members: Vec<Member<'a>>,
    reads: BTreeMap<usize, usize>,
    invalid: SiteId,
}

impl<'a> Lowering<'a> {
    /// The loops that start these statements and can join, if there are two.
    pub(super) fn joined_loops(
        &mut self,
        statements: &[usize],
        range: &Range<usize>,
    ) -> Option<Group<'a>> {
        if self.joined.separate || self.joined.inside || self.snapshots.is_some() {
            return None;
        }
        let mut constants = Vec::new();
        let mut members: Vec<Member<'a>> = Vec::new();
        let mut reads = BTreeMap::new();
        let mut invalid = None;
        let (mut length, mut kept, mut size) = (0, 0, 0);
        // Slots of the group: every result, the sequences with an item for
        // each item of the source, those that count, and items that count.
        let mut results = BTreeSet::new();
        let mut streams = BTreeSet::new();
        let mut counts = BTreeSet::new();
        let mut lanes = BTreeSet::new();
        for (at, &index) in statements.iter().enumerate() {
            let step: &'a Prepared<'a> = &self.steps[index];
            if step.meter.is_some() || !step.checks.is_empty() || step.warn.is_some() {
                break;
            }
            // The last step of a called body can be a loop.
            if self.shared_at(index, range).is_some() {
                break;
            }
            if self.constant_int(index + 1).is_some() {
                constants.push(index);
                continue;
            }
            let source = self.plan.steps[index].src;
            let first = members.first().map(|member| member.source);
            let base = first.is_none_or(|first| first == source);
            if !base && !streams.contains(&source) {
                break;
            }
            let mut counting = false;
            let stage = match step.op {
                _ if streams.contains(&source) && self.renames(index) => {
                    counting = counts.contains(&source);
                    Stage::Same
                }
                Operation::Rows(rows::Operation::FromBytes { get, .. }) if base => {
                    Stage::Bytes { get }
                }
                Operation::Sequence(sequence::Operation::Loop(spec)) => {
                    let flat = matches!(spec.output, None | Some((Cell::Int | Cell::Bool, ..)));
                    let state = spec.state.is_none_or(|(state, seed)| {
                        self.plan.slots[state].whole() && !results.contains(&seed)
                    });
                    if !flat || !state {
                        break;
                    }
                    if counts.contains(&source) {
                        lanes.insert(spec.item);
                    }
                    let Some(found) = self.body_reads(spec.body, &results, &streams, &lanes) else {
                        break;
                    };
                    size += spec.body.steps.len();
                    if size > MAX_STEPS {
                        break;
                    }
                    counting = spec.output.is_some() && self.counts(&spec);
                    invalid.get_or_insert(spec.invalid_cursor);
                    reads.extend(found);
                    Stage::Loop(spec)
                }
                Operation::Sequence(sequence::Operation::Filter {
                    mask,
                    allocation,
                    invalid_cursor,
                    ..
                }) if streams.contains(&mask)
                    && streams.contains(&source)
                    && sequence::is_flat(&self.plan.slots[index + 1]) =>
                {
                    Stage::Filter {
                        mask,
                        allocation,
                        invalid: invalid_cursor,
                    }
                }
                _ => break,
            };
            results.insert(index + 1);
            let sequence = match stage {
                Stage::Bytes { .. } | Stage::Same => true,
                Stage::Loop(spec) => spec.output.is_some(),
                Stage::Filter { .. } => false,
            };
            if sequence {
                streams.insert(index + 1);
            }
            if counting {
                counts.insert(index + 1);
            }
            members.push(Member {
                step: index,
                source,
                stage,
                counts: counting,
                stored: true,
            });
            (length, kept) = (at + 1, constants.len());
        }
        constants.truncate(kept);
        let invalid = invalid?;
        let loops = |member: &&Member<'_>| !matches!(member.stage, Stage::Same);
        if members.iter().filter(loops).count() < 2 {
            return None;
        }
        let readers = self
            .joined
            .readers
            .get_or_insert_with(|| Rc::new(Readers::new(self.plan)))
            .clone();
        let inside: BTreeSet<_> = members.iter().map(|member| member.step).collect();
        // The argument of a body also names the source, which its loop reads.
        let argument = |reader: usize| {
            let op = &self.steps[reader].op;
            matches!(op, Operation::Sequence(sequence::Operation::CallbackInput))
        };
        let own =
            |reader| inside.contains(&reader) || reads.contains_key(&reader) || argument(reader);
        let mut named = BTreeSet::new();
        for member in members.iter_mut().rev() {
            let slot = member.step + 1;
            member.stored = named.contains(&slot) || !readers.all(slot, own);
            if member.stored && matches!(member.stage, Stage::Same) {
                named.insert(member.source);
            }
        }
        // Bytes that something else reads have the storage of rows.
        let bytes = |member: &Member<'_>| matches!(member.stage, Stage::Bytes { .. });
        if members.iter().any(|member| bytes(member) && member.stored) {
            return None;
        }
        Some(Group {
            length,
            constants,
            members,
            reads,
            invalid,
        })
    }

    /// The statements of each group in a loop or a branch, if nothing calls a
    /// shared body. A step outside of them runs once. A call there may store a
    /// sequence, because expanding it makes the entry larger, and LLVM then
    /// keeps values of its hot loops in memory.
    pub(in crate::composite::scalars::native_ssa) fn groups(&mut self) -> Vec<Vec<usize>> {
        let blocks = self.plan.steps.iter().flat_map(|step| step.op.nested());
        let ranges: Vec<_> = blocks.map(|block| block.steps.clone()).collect();
        let mut found = Vec::new();
        for range in ranges {
            let statements = self.statements_of(&range);
            let mut next = 0;
            while next < statements.len() {
                let group = self.joined_loops(&statements[next..], &range);
                let length = group.map_or(1, |group| group.length);
                if length > 1 {
                    found.push(statements[next..next + length].to_vec());
                }
                next += length;
            }
        }
        found
    }

    /// Whether a step gives a value a declared type that it already has.
    fn renames(&self, index: usize) -> bool {
        let step = &self.plan.steps[index];
        matches!(step.op, ScalarOp::Ascribe(..))
            && self.plan.slots[step.src] == self.plan.slots[index + 1]
            && match &self.steps[index].op {
                Operation::Alias
                | Operation::Aggregate
                | Operation::Sequence(sequence::Operation::Alias)
                | Operation::Rows(rows::Operation::Alias) => true,
                Operation::Value(values::Operation::Checked(extents)) => extents.is_empty(),
                _ => false,
            }
    }

    /// The Int constant in a slot, if it is one.
    fn constant_int(&self, slot: usize) -> Option<i64> {
        let step = slot.checked_sub(1)?;
        match self.steps[step].op {
            Operation::Constant(Constant::I64(value)) => Some(value),
            Operation::Negate(..) => self.constant_int(self.plan.steps[step].src)?.checked_neg(),
            _ => None,
        }
    }

    /// Whether a scan gives each item its position.
    fn counts(&self, spec: &sequence::Loop<'_>) -> bool {
        let Some((state, seed)) = spec.state else {
            return false;
        };
        if self.constant_int(seed) != Some(-1) || spec.body.result != spec.body.steps.end {
            return false;
        }
        let last = spec.body.result - 1;
        let Operation::Binary {
            rhs,
            op: BinaryOp::Math { op: Math::Add, .. },
        } = self.steps[last].op
        else {
            return false;
        };
        let sides = [self.plan.steps[last].src, rhs];
        spec.body.steps.contains(&last)
            && [sides, [sides[1], sides[0]]]
                .iter()
                .any(|&[a, b]| a == state && self.constant_int(b) == Some(1))
    }

    /// The steps of a body that read a sequence of the group at the current
    /// item. `None` if the body reads the group in another way, or does more
    /// than compute scalars.
    fn body_reads(
        &self,
        body: &Block,
        results: &BTreeSet<usize>,
        streams: &BTreeSet<usize>,
        lanes: &BTreeSet<usize>,
    ) -> Option<Vec<(usize, usize)>> {
        let mut reads = Vec::new();
        if results.contains(&body.result) {
            return None;
        }
        for index in body.steps.clone() {
            let step = &self.steps[index];
            let plan = &self.plan.steps[index];
            // A helper that takes a collection gives it a declared type, and
            // `match ()` has a value without lanes.
            let empty = self.plan.slots[index + 1] == Kind::Unit
                && matches!(plan.op, ScalarOp::Constant(..));
            if !empty && !self.renames(index) {
                scalar_type(&self.plan.slots[index + 1])?;
            }
            if step.meter.is_some() || !step.checks.is_empty() || step.warn.is_some() {
                return None;
            }
            match step.op {
                Operation::Sequence(sequence::Operation::CallbackInput) => continue,
                Operation::Sequence(sequence::Operation::Index { offset, .. })
                    if results.contains(&plan.src) =>
                {
                    if !streams.contains(&plan.src) || !lanes.contains(&offset) {
                        return None;
                    }
                    reads.push((index, plan.src));
                    continue;
                }
                Operation::Constant(_)
                | Operation::Alias
                | Operation::I64ToF64
                | Operation::I64ToF32
                | Operation::F32ToF64
                | Operation::F64ToF32
                | Operation::FloatToI64
                | Operation::Sqrt
                | Operation::Negate(..)
                | Operation::Not
                | Operation::Binary { .. }
                | Operation::Select { .. }
                | Operation::ShortCircuit { .. }
                | Operation::Sequence(
                    sequence::Operation::Index { .. } | sequence::Operation::Length,
                )
                | Operation::Value(values::Operation::Bytes(
                    byte_values::Operation::Index { .. } | byte_values::Operation::Length,
                )) => {}
                // The value of a U8 or of an Int with bounds.
                Operation::Value(values::Operation::Checked(ref extents))
                    if extents.is_empty() && matches!(plan.op, ScalarOp::Unary(Unary::ToInt | Unary::ToI64)) => {}
                _ if empty || self.renames(index) => {}
                // Its patterns only compare the subject, and the arms are
                // among these steps.
                Operation::Aggregate
                    if matches!(plan.op, ScalarOp::Match(_))
                        && (self.plan.slots[plan.src] == Kind::Unit
                            || scalar_type(&self.plan.slots[plan.src]).is_some()) => {}
                _ => return None,
            }
            let inner = plan.op.nested().iter().map(|block| block.result);
            if flow::operands(plan)
                .chain(inner)
                .any(|slot| results.contains(&slot))
                || matches!(plan.op, ScalarOp::Argument(_))
            {
                return None;
            }
        }
        Some(reads)
    }

    /// Write a group as one loop, and after it the separate loops that report
    /// a failure.
    pub(super) fn join_loops(
        &mut self,
        builder: &mut Builder<'_>,
        mut block: BlockId,
        group: Group<'a>,
        statements: &[usize],
    ) -> Result<BlockId, Error> {
        let Group {
            constants,
            members,
            reads,
            invalid,
            ..
        } = group;
        let steps = self.steps;
        // A failure in an outlined closure would not leave for the separate
        // loops. There is none: the caller outlines closures only if the
        // profile has no sequences (`with_sequence`), because in place their
        // captured loans and owners are ordinary values of each loop. Loops
        // join only over sequences.
        if !self.calls.is_empty() {
            let why = "a loop was joined in a program with outlined closures";
            return Err(Location::block(block).error(Problem::Internal(why)));
        }
        for &index in &constants {
            block = self.statements(builder, block, index..index + 1, &[index])?;
        }
        let metadata = &steps[members[0].step].metadata;
        let base = members[0].source;
        let (extent, count) = match members[0].stage {
            Stage::Loop(spec) => (
                Extent::Items(base, spec.cell),
                self.item_count(builder, block, base, spec.cell, metadata)?,
            ),
            _ => {
                let bytes = self.value(base);
                let count = one(builder, block, Op::Len(bytes), metadata)?;
                (Extent::Value(bytes), count)
            }
        };
        let outside = self.collection_owners.len();
        let mut stores = BTreeMap::new();
        for member in members.iter().filter(|member| member.stored) {
            let (cell, allocate, site) = match member.stage {
                Stage::Loop(sequence::Loop {
                    output: Some(output),
                    ..
                }) => output,
                Stage::Filter {
                    allocation: (allocate, site),
                    ..
                } => (Cell::Int, allocate, site),
                _ => continue,
            };
            let metadata = &steps[member.step].metadata;
            let storage = (cell, allocate, site);
            let owner = self.allocate_items(builder, &mut block, storage, count, metadata)?;
            stores.insert(member.step, (owner, cell));
        }
        let zero = one(builder, block, Op::Const(Constant::I64(0)), metadata)?;
        let seeds: Vec<_> = members
            .iter()
            .filter(|member| member.carries())
            .map(|member| match member.stage {
                Stage::Loop(spec) => self.value(spec.state.expect("a carried state").1),
                _ => zero,
            })
            .collect();
        let owners = self.collection_owners.clone();
        let separate = builder.block(&[], metadata.clone())?;
        self.joined.reads = reads;
        self.joined.inside = true;
        builder.redirect(Some(separate));
        let ends = self.counted_loop(
            builder,
            &mut block,
            extent,
            seeds,
            invalid,
            metadata,
            |this, builder, work, lane, state| {
                this.joined.current.clear();
                let mut state = state.iter().copied();
                let mut next = Vec::new();
                for member in &members {
                    let carried = member.carries().then(|| state.next().expect("a word"));
                    let word = this.join_member(
                        builder,
                        work,
                        member,
                        lane,
                        carried,
                        stores.get(&member.step).copied(),
                    )?;
                    next.extend(carried.and(word));
                }
                Ok(next)
            },
        )?;
        builder.redirect(None);
        self.joined.inside = false;
        self.joined.reads.clear();
        self.joined.current.clear();
        let mut ends = ends.into_iter();
        for member in &members {
            let end = member.carries().then(|| ends.next().expect("a word"));
            let slot = member.step + 1;
            let owner = stores
                .get(&member.step)
                .map(|&(owner, _)| self.collection_owners[owner].1);
            let value = match (member.stage, owner) {
                (Stage::Filter { .. }, None) | (Stage::Bytes { .. }, _) => continue,
                (Stage::Same, _) if !member.stored => continue,
                (Stage::Same, _) => self.value(member.source),
                (Stage::Loop(spec), None) if spec.output.is_some() => continue,
                (Stage::Loop(_), owner) => owner.or(end).expect("a result"),
                (
                    Stage::Filter {
                        allocation,
                        invalid,
                        ..
                    },
                    Some(all),
                ) => {
                    // The loop had room for every item. Keep what it needed.
                    let metadata = &steps[member.step].metadata;
                    self.define(builder, slot, vec![all]);
                    let count = end.expect("a count");
                    self.copy_range(
                        builder, &mut block, slot, zero, count, allocation, invalid, metadata,
                    )?
                }
            };
            self.define(builder, slot, vec![value]);
        }
        let mut room = Vec::new();
        for member in &members {
            if let (Stage::Filter { .. }, Some(&(owner, _))) =
                (member.stage, stores.get(&member.step))
            {
                room.push(self.collection_owners[owner].1);
            }
        }
        if !room.is_empty() {
            self.collection_owners
                .retain(|(_, owner)| !room.contains(owner));
            self.scope_ends.entry(block).or_default().extend(room);
            // A scope cannot end in a block that returns, as the next may.
            let next = builder.block(&[], metadata.clone())?;
            let term = Terminator::Jump(Edge::new(next, []));
            builder.terminate(block, term, metadata.clone())?;
            block = next;
        }
        self.separate_loops(builder, separate, owners, outside, invalid, statements)?;
        Ok(block)
    }

    /// Run the loops one after the other. One of them fails.
    fn separate_loops(
        &mut self,
        builder: &mut Builder<'_>,
        block: BlockId,
        owners: Vec<(crate::native_ssa::Type, ValueId)>,
        outside: usize,
        invalid: SiteId,
        statements: &[usize],
    ) -> Result<(), Error> {
        let range = statements[0]..statements[statements.len() - 1] + 1;
        let after = std::mem::replace(&mut self.collection_owners, owners);
        let slots: Vec<_> = statements
            .iter()
            .map(|&index| (index + 1, self.slots[index + 1].clone()))
            .collect();
        self.end_scope(block, outside, &[]);
        self.joined.separate = true;
        let end = self.statements(builder, block, range, statements)?;
        self.joined.separate = false;
        let last = statements[statements.len() - 1];
        let term = Terminator::Fail {
            site: invalid,
            lane: None,
        };
        builder.terminate(end, term, self.steps[last].metadata.clone())?;
        self.collection_owners = after;
        for (slot, values) in slots {
            self.slots[slot] = values;
        }
        Ok(())
    }

    /// One item of one loop of a group. Returns the word that it carries on.
    fn join_member(
        &mut self,
        builder: &mut Builder<'_>,
        work: &mut BlockId,
        member: &Member<'a>,
        lane: ValueId,
        carried: Option<ValueId>,
        store: Option<(usize, Cell)>,
    ) -> Result<Option<ValueId>, Error> {
        let metadata = &self.steps[member.step].metadata;
        let slot = member.step + 1;
        let (item, invalid, word) = match member.stage {
            Stage::Same => (self.joined.current[&member.source].clone(), None, None),
            Stage::Bytes { get } => {
                let call = Op::Call(get, vec![self.value(member.source), lane]);
                (vec![one(builder, *work, call, metadata)?], None, None)
            }
            Stage::Loop(spec) if member.counts => (vec![lane], Some(spec.invalid_cursor), None),
            Stage::Loop(spec) => {
                if let Some(item) = self.joined.current.get(&member.source) {
                    let item = item.clone();
                    self.define(builder, spec.item, item);
                } else {
                    let map = sequence::Map {
                        source: member.source,
                        cell: spec.cell,
                        item: spec.item,
                        body: spec.body,
                    };
                    let invalid = spec.invalid_cursor;
                    self.bind_item(builder, work, &map, lane, invalid, metadata)?;
                }
                if let (Some((state, _)), Some(value)) = (spec.state, carried) {
                    self.define(builder, state, vec![value]);
                }
                *work = self.region_steps(builder, *work, spec.body.steps.clone())?;
                let result = self.values(spec.body.result).to_vec();
                let word = carried.map(|_| result[0]);
                (result, Some(spec.invalid_cursor), word)
            }
            Stage::Filter { mask, invalid, .. } => {
                let (Some(count), Some((owner, _))) = (carried, store) else {
                    return Ok(None);
                };
                // Write every item, but step past the ones to keep only, so
                // that the processor has no choice to predict.
                let item = self.joined.current[&member.source][0];
                self.store(builder, work, owner, count, item, invalid, metadata)?;
                let keep = self.joined.current[&mask][0];
                let [none, unit] = [0, 1].map(|value| Op::Const(Constant::I64(value)));
                let none = one(builder, *work, none, metadata)?;
                let unit = one(builder, *work, unit, metadata)?;
                let more = one(builder, *work, Op::Select(keep, unit, none), metadata)?;
                let count = one(builder, *work, Op::WrapAdd(count, more), metadata)?;
                return Ok(Some(count));
            }
        };
        if let (Some(store), Some(invalid)) = (store, invalid) {
            self.store_values(builder, work, store, lane, &item, invalid, metadata)?;
        }
        self.joined.current.insert(slot, item);
        Ok(word)
    }
}

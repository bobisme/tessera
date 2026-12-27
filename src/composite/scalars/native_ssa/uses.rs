//! Later reads of each lane of a plan slot. An update may take over an owner
//! only when nothing reads it afterwards. The storage verifier checks the
//! emitted program independently: a missed read is a use of a consumed owner,
//! which refuses the build.
//!
//! Reads are counted for each lane, because a record update reads the whole
//! old record but drops the lanes it replaces. Loops need no rule here: the
//! lowering never takes an owner acquired outside the loop it is in, and the
//! state slot is bound anew by each iteration.
use super::{
    super::{
        Block, ByteOp, Plan, ScalarOp, Step, Sum, TextOp, flow, origins,
        patterns::{Projection, SumCase},
        tables::TableOp,
    },
    aggregate::{Case, Shape},
    extents,
};
use crate::modules::HostOp;
use std::{collections::BTreeMap, ops::Range};

/// A moment of one evaluation. Every read has its own time.
#[derive(Clone, Copy, Debug)]
pub(super) struct Point {
    time: usize,
    region: usize,
}

struct Region {
    parent: Option<usize>,
    /// The step that evaluates this region.
    step: usize,
    /// Whether no other region of that step runs after this one.
    exclusive: bool,
    /// Whether the region leaves owners from outside it in place, because it
    /// may run again or another region may follow.
    held: bool,
}

struct Read {
    at: Point,
    /// The step that reads, unless a region returns the value.
    step: Option<usize>,
    lanes: Vec<bool>,
}

pub(super) struct Uses {
    reads: Vec<Vec<Read>>,
    regions: Vec<Region>,
    /// Before the operands of each step.
    before: Vec<Point>,
    /// Just after each step.
    after: Vec<Point>,
    /// After the operands of a step and before its first region.
    entry: Vec<Point>,
    /// After the result of each region of a step.
    end: BTreeMap<(usize, usize), Point>,
    /// The time, slot and position of every read, in the order of time.
    order: std::cell::OnceCell<Vec<(usize, usize, usize)>>,
}

#[cfg(test)]
thread_local! {
    /// Pretend that nothing is read again, to test what a missed read does.
    pub(super) static MISS_READS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

struct Walk<'a> {
    plan: &'a Plan,
    shape: &'a dyn Fn(usize) -> &'a Shape,
    /// The lanes of each slot that some later step needs.
    needed: Vec<Vec<bool>>,
    /// Slots that a step reads although they are not among its operands.
    extra: BTreeMap<usize, Vec<usize>>,
    time: usize,
    uses: Uses,
}

impl Uses {
    pub(super) fn new<'a>(
        plan: &'a Plan,
        shape: &'a dyn Fn(usize) -> &'a Shape,
        results: &[usize],
        extra: BTreeMap<usize, Vec<usize>>,
    ) -> Self {
        let start = Point { time: 0, region: 0 };
        let count = plan.steps.len();
        let mut walk = Walk {
            plan,
            shape,
            needed: needed(plan, shape, results),
            extra,
            time: 0,
            uses: Self {
                reads: (0..=count).map(|_| Vec::new()).collect(),
                regions: vec![Region {
                    parent: None,
                    step: count,
                    exclusive: false,
                    held: false,
                }],
                before: vec![start; count],
                after: vec![start; count],
                entry: vec![start; count],
                end: BTreeMap::new(),
                order: Default::default(),
            },
        };
        walk.region(0..count, 0);
        for &slot in results {
            walk.read_all(slot, 0);
        }
        walk.uses
    }

    pub(super) fn after(&self, step: usize) -> Point {
        self.after[step]
    }

    /// Before and after a run of whole statements.
    pub(super) fn around(&self, plan: &Plan, steps: &Range<usize>) -> [Point; 2] {
        let first = plan.block_steps(steps.clone()).next();
        [
            self.before[first.expect("a body has a step")],
            self.after[steps.end - 1],
        ]
    }

    /// The lanes that a run of statements reads of each slot from before it.
    pub(super) fn reads_in(&self, plan: &Plan, steps: &Range<usize>) -> BTreeMap<usize, Vec<bool>> {
        let [before, after] = self.around(plan, steps);
        let mut found = BTreeMap::new();
        let order = self.order.get_or_init(|| {
            let slots = self.reads.iter().enumerate();
            let all = slots.flat_map(|(slot, reads)| {
                let reads = reads.iter().enumerate();
                reads.map(move |(at, read)| (read.at.time, slot, at))
            });
            let mut all: Vec<_> = all.collect();
            all.sort_unstable();
            all
        });
        let first = order.partition_point(|read| read.0 < before.time);
        let inside = order[first..].iter().take_while(|read| read.0 < after.time);
        for &(_, slot, at) in inside.filter(|read| read.1 <= steps.start) {
            let read = &self.reads[slot][at];
            let lanes = found
                .entry(slot)
                .or_insert_with(|| vec![false; read.lanes.len()]);
            for (known, &lane) in lanes.iter_mut().zip(&read.lanes) {
                *known |= lane;
            }
        }
        found
    }

    pub(super) fn entry(&self, step: usize) -> Point {
        self.entry[step]
    }

    pub(super) fn end(&self, step: usize, block: usize) -> Point {
        self.end[&(step, block)]
    }

    /// Whether an evaluation that has reached `point` may still read a lane.
    pub(super) fn read_after(&self, slot: usize, lane: usize, point: Point) -> bool {
        #[cfg(test)]
        if MISS_READS.get() {
            return false;
        }
        self.later(slot, lane, point).next().is_some()
    }

    /// Whether an evaluation that has reached `point` may still read a lane,
    /// or `None` if it may do so after leaving the region of `point`.
    pub(super) fn read_within(&self, slot: usize, lane: usize, point: Point) -> Option<bool> {
        if !self.read_after(slot, lane, point) {
            return Some(false);
        }
        let mut later = self.later(slot, lane, point);
        later
            .all(|read| self.path(read.at.region).contains(&point.region))
            .then_some(true)
    }

    fn later(&self, slot: usize, lane: usize, point: Point) -> impl Iterator<Item = &Read> {
        self.reads[slot].iter().filter(move |read| {
            read.at.time > point.time
                && read.lanes[lane]
                && !self.exclusive(point.region, read.at.region)
        })
    }

    /// The updates that store a value in the table held by a lane, if nothing
    /// else reads the table after `point` and each update may take an owner
    /// that is live there. Reads that only regroup lanes are followed.
    pub(super) fn updates<'a>(
        &self,
        plan: &'a Plan,
        shape: &dyn Fn(usize) -> &'a Shape,
        slot: usize,
        lane: usize,
        point: Point,
    ) -> Option<Vec<usize>> {
        let mut updates = Vec::new();
        let mut work = vec![(slot, lane, point)];
        while let Some((slot, lane, from)) = work.pop() {
            for read in self.later(slot, lane, from) {
                let step = read
                    .step
                    .filter(|_| self.may_take(point.region, read.at.region));
                if let Some(step) = step {
                    if stored(&plan.steps[step], slot).is_some() {
                        updates.push(step);
                        continue;
                    }
                    if let Some(lanes) = regrouped(plan, step, shape, slot, lane) {
                        work.extend(lanes.into_iter().map(|lane| (step + 1, lane, read.at)));
                        continue;
                    }
                }
                #[cfg(test)]
                if MISS_READS.get() {
                    continue;
                }
                return None;
            }
        }
        Some(updates)
    }

    /// Whether every later read of a lane leaves its value in place, so that
    /// a view of it costs nothing. An update would have to copy the value
    /// while the view is live. Reads that only regroup lanes are followed.
    pub(super) fn only_viewed<'a>(
        &self,
        plan: &'a Plan,
        shape: &dyn Fn(usize) -> &'a Shape,
        slot: usize,
        lane: usize,
        point: Point,
    ) -> bool {
        let mut work = vec![(slot, lane, point)];
        while let Some((slot, lane, from)) = work.pop() {
            for read in self.later(slot, lane, from) {
                let Some(step) = read.step else {
                    return false;
                };
                if views(plan, step, slot) {
                    continue;
                }
                // An ascription that checks no extent is the same value.
                if matches!(plan.steps[step].op, ScalarOp::Ascribe(..))
                    && !plan.slots[step + 1].has_shape()
                    && shape(slot) == shape(step + 1)
                {
                    work.push((step + 1, lane, read.at));
                    continue;
                }
                let Some(lanes) = regrouped(plan, step, shape, slot, lane) else {
                    return false;
                };
                work.extend(lanes.into_iter().map(|lane| (step + 1, lane, read.at)));
            }
        }
        true
    }

    /// Whether no evaluation runs two of these steps.
    pub(super) fn alternatives(&self, steps: &[usize]) -> bool {
        steps.iter().enumerate().all(|(at, &step)| {
            let region = self.after[step].region;
            steps[..at]
                .iter()
                .all(|&earlier| self.exclusive(self.after[earlier].region, region))
        })
    }

    /// Whether an owner that is live in the region `from` may be taken in
    /// `to`, which `from` can reach.
    fn may_take(&self, from: usize, to: usize) -> bool {
        let from = self.path(from);
        let entered = self.path(to).into_iter().filter(|at| !from.contains(at));
        !entered.into_iter().any(|region| self.regions[region].held)
    }

    /// A region and those around it, from the outermost.
    fn path(&self, region: usize) -> Vec<usize> {
        let mut path: Vec<_> =
            std::iter::successors(Some(region), |&at| self.regions[at].parent).collect();
        path.reverse();
        path
    }

    /// Whether running `from` rules out running the later region `to`.
    fn exclusive(&self, from: usize, to: usize) -> bool {
        let (from, to) = (self.path(from), self.path(to));
        let split = from.iter().zip(&to).find(|(a, b)| a != b);
        split.is_some_and(|(&a, &b)| {
            self.regions[a].step == self.regions[b].step && self.regions[a].exclusive
        })
    }
}

impl Walk<'_> {
    fn tick(&mut self, region: usize) -> Point {
        self.time += 1;
        Point {
            time: self.time,
            region,
        }
    }

    fn read(&mut self, slot: usize, lanes: Vec<bool>, region: usize, step: Option<usize>) {
        let at = self.tick(region);
        if lanes.contains(&true) {
            self.uses.reads[slot].push(Read { at, step, lanes });
        }
    }

    fn read_all(&mut self, slot: usize, region: usize) {
        self.read_whole(slot, region, None);
    }

    fn read_whole(&mut self, slot: usize, region: usize, step: Option<usize>) {
        let lanes = vec![true; (self.shape)(slot).width()];
        self.read(slot, lanes, region, step);
    }

    fn region(&mut self, range: Range<usize>, region: usize) {
        for index in self.plan.block_steps(range).collect::<Vec<_>>() {
            self.step(index, region);
        }
    }

    fn step(&mut self, index: usize, region: usize) {
        let step = &self.plan.steps[index];
        let blocks = step.op.nested();
        self.uses.before[index] = self.tick(region);
        if blocks.is_empty() {
            for (slot, lanes) in all_reads(self.plan, index, self.shape, &self.needed[index + 1]) {
                self.read(slot, lanes, region, Some(index));
            }
        } else {
            for slot in outer(step) {
                self.read_whole(slot, region, Some(index));
            }
            if let Some(lanes) = opened(step, self.shape) {
                self.read(step.src, lanes, region, Some(index));
            }
            self.uses.entry[index] = self.tick(region);
            for (at, block) in blocks.iter().enumerate() {
                self.uses.regions.push(Region {
                    parent: Some(region),
                    step: index,
                    exclusive: exclusive(&step.op, at),
                    held: held(&step.op, at),
                });
                let inner = self.uses.regions.len() - 1;
                if step.op.repeats_region() {
                    self.read_whole(step.src, inner, Some(index));
                }
                self.region(block.steps.clone(), inner);
                // The bindings of an arm without a guard have no result.
                let bindings = matches!(&step.op, ScalarOp::Match(branch)
                    if at.is_multiple_of(2) && !branch.arms[at / 2].guarded);
                if !bindings {
                    self.read_all(block.result, inner);
                }
                let end = self.tick(inner);
                self.uses.end.insert((index, at), end);
            }
        }
        for slot in self.extra.remove(&index).unwrap_or_default() {
            self.read_all(slot, region);
        }
        self.uses.after[index] = self.tick(region);
    }
}

/// Whether a step reads this operand without a wish to take it over.
fn views(plan: &Plan, index: usize, slot: usize) -> bool {
    let step = &plan.steps[index];
    match &step.op {
        // A vector is the sequence itself; other cells are copied.
        ScalarOp::Text(TextOp::Stack, _) => super::matrices::is_matrix(&plan.slots[index + 1]),
        ScalarOp::Text(op, _) => matches!(
            op,
            TextOp::Encode
                | TextOp::ToRunes
                | TextOp::FromRunes
                | TextOp::RuneIds
                | TextOp::BadSegmentOffset
                | TextOp::Words
                | TextOp::ScalarOffsets
                | TextOp::Graphemes
                | TextOp::GraphemeOffsets
                | TextOp::SplitLiteral
                | TextOp::RegexSpans
                | TextOp::RealFromDecimal
                | TextOp::Schema(_)
                | TextOp::Length
                | TextOp::Index
                | TextOp::Slice
                | TextOp::SliceBytes
                | TextOp::Sort
                | TextOp::SortBy
                | TextOp::Reverse
                | TextOp::Distinct
                | TextOp::ByteStorage(ByteOp::Pack | ByteOp::Unpack)
                | TextOp::Reduce(_)
        ),
        ScalarOp::Unary(_)
        | ScalarOp::Binary(..)
        | ScalarOp::Host(HostOp::Time(_), _)
        | ScalarOp::Map { .. }
        | ScalarOp::Origin(origins::Op::ZipAligned(_) | origins::Op::Join(..)) => true,
        ScalarOp::TryFold { seed, .. } => *seed != slot,
        ScalarOp::Repeat(repeat) => repeat.seed != Some(slot),
        _ => false,
    }
}

/// Whether the evaluation leaves the step after this region.
fn exclusive(op: &ScalarOp, block: usize) -> bool {
    match op {
        ScalarOp::Select { .. } => true,
        // A guard may fail and pass control to the next arm.
        ScalarOp::Match(_) => block % 2 == 1,
        _ => false,
    }
}

/// Whether the lowering holds outer owners in place during this region.
fn held(op: &ScalarOp, block: usize) -> bool {
    match op {
        ScalarOp::Match(_) => block.is_multiple_of(2),
        ScalarOp::Select { .. } | ScalarOp::Boundary(_) => false,
        _ => true,
    }
}

/// The key slot of a step that stores a value in the table of `slot`.
pub(super) fn stored(step: &Step, slot: usize) -> Option<usize> {
    match step.op {
        ScalarOp::Text(
            TextOp::Table(TableOp::MapInsert | TableOp::StoreOptionalEntry),
            [Some(key), Some(value)],
        ) if step.src == slot && key != slot && value != slot => Some(key),
        _ => None,
    }
}

/// Whether two slots of one evaluation hold the same value: the same constant,
/// or the same field of the same value.
pub(super) fn same(plan: &Plan, a: usize, b: usize) -> bool {
    if a == b {
        return true;
    }
    let step = |slot: usize| slot.checked_sub(1).and_then(|at| plan.steps.get(at));
    let field = |step: &Step| match &step.op {
        ScalarOp::Field(key) | ScalarOp::MatchProject(Projection::Field(key)) => {
            plan.slots[step.src].field(key).map(|(at, _)| at)
        }
        _ => None,
    };
    let Some((a, b)) = step(a).zip(step(b)) else {
        return false;
    };
    match (&a.op, &b.op) {
        (ScalarOp::Constant(a, _), ScalarOp::Constant(b, _)) => a == b,
        _ => field(a).is_some() && field(a) == field(b) && same(plan, a.src, b.src),
    }
}

/// The result lanes that are this lane of an operand, if the step does
/// nothing but regroup lanes.
fn regrouped<'a>(
    plan: &Plan,
    index: usize,
    shape: &dyn Fn(usize) -> &'a Shape,
    slot: usize,
    lane: usize,
) -> Option<Vec<usize>> {
    // A box is opened or made, so its lane is no lane of the other side.
    let regroups = match &plan.steps[index].op {
        ScalarOp::MatchProject(Projection::Payload(ctor, _))
            if shape(plan.steps[index].src).box_of(&ctor.nominal).is_some() =>
        {
            false
        }
        ScalarOp::Construct(..) if matches!(shape(index + 1), Shape::Boxed(_)) => false,
        ScalarOp::Field(_)
        | ScalarOp::MatchProject(_)
        | ScalarOp::Product(..)
        | ScalarOp::RecordUpdate(_)
        | ScalarOp::Sum(Sum::Some | Sum::Ok | Sum::Err) => true,
        ScalarOp::Construct(ctor, _) => ctor.checked_payload.is_empty(),
        _ => false,
    };
    let demands = extents::demands(plan, index);
    if demands.iter().any(|d| d.slot == slot && d.compares()) {
        return None;
    }
    let width = shape(index + 1).width();
    let mut found = Vec::new();
    for result in (0..width).filter(|_| regroups) {
        let mut needed = vec![false; width];
        needed[result] = true;
        let mut sources = Vec::new();
        for (slot, lanes) in reads(plan, index, shape, &needed) {
            let lanes = lanes.iter().enumerate().filter(|&(_, &lane)| lane);
            sources.extend(lanes.map(|(lane, _)| (slot, lane)));
        }
        if sources.contains(&(slot, lane)) {
            if sources.len() != 1 {
                return None;
            }
            found.push(result);
        }
    }
    regroups.then_some(found)
}

/// Operands that a step with regions reads before it enters the first one.
fn outer(step: &Step) -> Vec<usize> {
    match &step.op {
        // Patterns test only tags and scalars; projections read the rest.
        ScalarOp::Match(_) | ScalarOp::Boundary(_) => vec![],
        ScalarOp::Repeat(repeat) => [Some(step.src), repeat.seed, repeat.offsets]
            .into_iter()
            .flatten()
            .collect(),
        ScalarOp::TryFold { seed, .. } => vec![step.src, *seed],
        ScalarOp::TaskGroup(group) => {
            let items = group.op.maps().then_some(step.src);
            let operands = [items, group.limit, Some(group.rights), group.deadline];
            operands.into_iter().flatten().collect()
        }
        ScalarOp::TaskPair(_) => vec![],
        _ => vec![step.src],
    }
}

/// The boxes that the patterns of a match may open. Their tags lie in memory,
/// so testing them reads the owner.
/// `needed` has every lane of the matched value already: the last arm has no
/// guard, so the result of its bindings is that value.
fn opened<'a>(step: &Step, shape: &dyn Fn(usize) -> &'a Shape) -> Option<Vec<bool>> {
    matches!(step.op, ScalarOp::Match(_)).then(|| shape(step.src).boxes())
}

/// The lanes of its operands that a step without regions reads. A comparison
/// with a declared extent reads its operand whatever the result needs.
fn all_reads<'a>(
    plan: &Plan,
    index: usize,
    shape: &dyn Fn(usize) -> &'a Shape,
    needed: &[bool],
) -> Vec<(usize, Vec<bool>)> {
    let mut found = reads(plan, index, shape, needed);
    let demands = extents::demands(plan, index);
    for slot in demands.iter().filter(|d| d.compares()).map(|d| d.slot) {
        found.push((slot, vec![true; shape(slot).width()]));
    }
    found
}

/// The lanes that the work of a step reads. A step that only regroups lanes
/// reads those that its own result needs.
fn reads<'a>(
    plan: &Plan,
    index: usize,
    shape: &dyn Fn(usize) -> &'a Shape,
    needed: &[bool],
) -> Vec<(usize, Vec<bool>)> {
    let step = &plan.steps[index];
    let source = step.src;
    let all = |slot: usize| (slot, vec![true; shape(slot).width()]);
    // A value stored under a wider shape is not tracked lane by lane.
    let part = |slot: usize, field: &Shape, lanes: &[bool]| {
        if shape(slot) == field {
            (slot, lanes.to_vec())
        } else {
            all(slot)
        }
    };
    let within = |range: Range<usize>| {
        let mut lanes = vec![false; shape(source).width()];
        lanes[range].copy_from_slice(needed);
        vec![(source, lanes)]
    };
    let result = shape(index + 1);
    match &step.op {
        // These name their source; the enclosing step reads it.
        ScalarOp::MapItem
        | ScalarOp::LoopInput { .. }
        | ScalarOp::MapErrInput
        | ScalarOp::FoldItem
        | ScalarOp::FoldState
        | ScalarOp::PairInput(_) => vec![],
        ScalarOp::Field(key) | ScalarOp::MatchProject(Projection::Field(key)) => {
            let (field, _) = plan.slots[source].field(key).expect("typed product field");
            within(shape(source).field(field).1)
        }
        ScalarOp::MatchProject(Projection::Payload(ctor, _))
            if let Some((_, lane)) = shape(source).box_of(&ctor.nominal) =>
        {
            let mut lanes = vec![false; shape(source).width()];
            lanes[lane] = true;
            vec![(source, lanes)]
        }
        ScalarOp::MatchProject(Projection::Payload(ctor, at)) => {
            let case = Case::Named(ctor.nominal.clone(), ctor.case.clone());
            let (_, payload, range) = shape(source).alternative(&case);
            let (_, field) = payload.field(*at);
            within(range.start + field.start..range.start + field.end)
        }
        ScalarOp::MatchProject(Projection::SumPayload(case)) => {
            within(shape(source).alternative(&Case::Sum(*case)).2)
        }
        // Only a type with an extent is checked against the value.
        ScalarOp::Ascribe(..) if !plan.slots[index + 1].has_shape() => {
            vec![part(source, result, needed)]
        }
        ScalarOp::ToSeq => vec![part(source, result, needed)],
        ScalarOp::Product(_, slots) => {
            let mut at = 0;
            let field = |&slot: &usize| {
                let start = at;
                at += shape(slot).width();
                (slot, needed[start..at].to_vec())
            };
            slots.iter().map(field).collect()
        }
        ScalarOp::RecordUpdate(updates) => {
            let mut kept = needed.to_vec();
            let mut found = Vec::new();
            for (key, slot) in updates {
                let (field, _) = plan.slots[source].field(key).expect("typed update");
                let (field, range) = result.field(field);
                // A repeated field takes its last value.
                found.push(part(*slot, field, &needed[range.clone()]));
                kept[range].fill(false);
            }
            found.push(if shape(source) == result {
                (source, kept)
            } else {
                all(source)
            });
            found
        }
        ScalarOp::Construct(ctor, args)
            if ctor.checked_payload.is_empty() && !matches!(result, Shape::Boxed(_)) =>
        {
            let case = Case::Named(ctor.nominal.clone(), ctor.case.clone());
            let (_, payload, range) = result.alternative(&case);
            let field = |(at, &slot): (usize, &usize)| {
                let (field, lanes) = payload.field(at);
                let lanes = range.start + lanes.start..range.start + lanes.end;
                part(slot, field, &needed[lanes])
            };
            args.iter().enumerate().map(field).collect()
        }
        ScalarOp::Sum(sum @ (Sum::Some | Sum::Ok | Sum::Err)) => {
            let case = match sum {
                Sum::Some => SumCase::Some,
                Sum::Ok => SumCase::Ok,
                _ => SumCase::Err,
            };
            let (_, payload, range) = result.alternative(&Case::Sum(case));
            vec![part(source, payload, &needed[range])]
        }
        ScalarOp::Transition { stop } => {
            let (payload, range) = result.transition(*stop);
            vec![part(source, payload, &needed[range])]
        }
        _ => flow::operands(step).map(all).collect(),
    }
}

/// The lanes of each slot that any later step needs, from last to first.
/// Results that cross a region keep every lane.
fn needed<'a>(
    plan: &Plan,
    shape: &dyn Fn(usize) -> &'a Shape,
    results: &[usize],
) -> Vec<Vec<bool>> {
    let mut needed: Vec<_> = (0..=plan.steps.len())
        .map(|slot| vec![false; shape(slot).width()])
        .collect();
    for &slot in results {
        needed[slot].fill(true);
    }
    for index in (0..plan.steps.len()).rev() {
        let step = &plan.steps[index];
        let blocks: &[Block] = step.op.nested();
        if blocks.is_empty() {
            for (slot, lanes) in all_reads(plan, index, shape, &needed[index + 1]) {
                for (known, lane) in needed[slot].iter_mut().zip(lanes) {
                    *known |= lane;
                }
            }
            continue;
        }
        for slot in outer(step)
            .into_iter()
            .chain(blocks.iter().map(|b| b.result))
        {
            needed[slot].fill(true);
        }
    }
    needed
}

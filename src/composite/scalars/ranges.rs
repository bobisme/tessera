//! Ranges without a list of their numbers.
//!
//! `a..<b` is library code that builds the list by doubling. The evaluator
//! knows where a plan has that code and makes a value with the first number and
//! the count instead (`items.rs`). Loops, `length`, indexing and slices read
//! that value directly. An operation that needs a list makes one, unless it
//! would be longer than [`LONGEST`]: then the program stops before the memory
//! is taken.
//!
//! The library code itself still runs for a range of up to [`SHOWN`] numbers
//! when something observes the steps. Limits on work and memory need no care:
//! they refuse a program with a range before it starts.
use super::{
    Binary, Evaluation, Exit, Interpolation, Kind, Plan, Repetition, Scalar, ScalarOp, Step,
    TextOp,
    items::{Items, LONGEST, SHOWN},
    resources,
    tables::TableOp,
};
use crate::{
    ExecutionFailure, FailureClass,
    modules::variants::LinkedTypes,
    observe::{Progress, coverage::ScalarEvent},
};
use std::sync::atomic::{AtomicUsize, Ordering};

/// What the evaluator does at a step, besides running it.
#[derive(Clone, Debug)]
pub(super) enum Note {
    Nothing,
    /// The library code for `low..<low + count` starts here. The steps before
    /// `end` belong to it, and the last one holds the value.
    Range {
        count: usize,
        low: Option<usize>,
        end: usize,
    },
    /// The step reads these slots as lists, and with `true` every sequence
    /// inside them.
    Lists(Vec<(usize, bool)>),
    /// The loop finds out whether the sequence has the value in this slot.
    Contains(usize),
}

/// The first number and the count.
pub(super) type Long = (i64, usize);

fn long(items: &Items<Scalar>) -> Option<Long> {
    items.as_range().filter(|&(_, len)| len > LONGEST)
}

/// A range somewhere in a value that is too long for a list.
pub(super) fn long_in(value: &Scalar) -> Option<Long> {
    match value {
        Scalar::Seq(items) if items.as_range().is_some() => long(items),
        Scalar::Seq(items) => match items.first() {
            None
            | Some(
                Scalar::Int(_)
                | Scalar::Real(_)
                | Scalar::F32(_)
                | Scalar::Bool(_)
                | Scalar::Rune(_)
                | Scalar::String(_)
                | Scalar::Bytes(_),
            ) => None,
            Some(_) => items.iter().find_map(long_in),
        },
        Scalar::Map(entries) => entries.iter().find_map(|(_, value)| long_in(value)),
        Scalar::Tuple(items) | Scalar::Variant(_, _, items) => items.iter().find_map(long_in),
        Scalar::Record(fields) => fields.iter().find_map(|(_, value)| long_in(value)),
        Scalar::Option(Some(value))
        | Scalar::Result(Ok(value) | Err(value))
        | Scalar::Transition { state: value, .. } => long_in(value),
        _ => None,
    }
}

fn written((start, len): Long) -> String {
    let last = start + (len - 1) as i64;
    match last.checked_add(1) {
        Some(end) => format!("{start}..<{end}"),
        None => format!("{start}..={last}"),
    }
}

fn refusal(operation: &str, len: usize, message: String) -> ExecutionFailure {
    ExecutionFailure::new(FailureClass::ResourceLimit, operation, message)
        .with_counts("elements", len, LONGEST)
}

pub(super) fn too_long(operation: &str, range: Long) -> ExecutionFailure {
    // The library functions of these names call it.
    let shown = if operation == "concatSeq" {
        "append or concat"
    } else {
        operation
    };
    let message = format!(
        "{shown} needs the numbers of {} as a list, which would have {} items, more than the limit of {LONGEST}; a loop over the range itself needs no list",
        written(range),
        range.1
    );
    refusal(operation, range.1, message)
}

/// A range that goes beyond 64 bits needs a list, whose numbers have memory of
/// their own.
const LONGEST_LARGE: usize = LONGEST >> 4;

fn too_wide(len: Option<usize>) -> ExecutionFailure {
    let message = format!(
        "a range that needs numbers beyond 64 bits can have at most {LONGEST_LARGE} items, and this one has more"
    );
    ExecutionFailure::new(FailureClass::ResourceLimit, "range", message).with_counts(
        "elements",
        len.unwrap_or(usize::MAX),
        LONGEST_LARGE,
    )
}

/// Refuse a join before its list is made. No other step gives more items than
/// its operands have, so this bounds every list that a program makes.
pub(super) fn check_join(step: &Step, parts: &[Scalar]) -> Result<(), ExecutionFailure> {
    if parts.len() == 1 {
        return Ok(());
    }
    let lens = parts.iter().map(super::value_ops::linear_len);
    let len = lens.fold(0_usize, usize::saturating_add);
    if len <= LONGEST {
        return Ok(());
    }
    Err(joined(step, "", len))
}

fn joined(step: &Step, least: &str, len: usize) -> ExecutionFailure {
    let operation = step.op.name();
    let message = format!(
        "append or concat would make a list of {least}{len} items, more than the limit of {LONGEST}"
    );
    resources::at(step, operation, refusal(operation, len, message))
}

/// The items in the parts that a `map` has made so far, if the next step only
/// joins them, as in `flatMap`. The parts together can take all memory before
/// `check_join` sees them.
pub(super) struct Parts<'a> {
    join: Option<&'a Step>,
    made: AtomicUsize,
}

impl<'a> Parts<'a> {
    pub(super) fn new(plan: &'a Plan, map: usize) -> Self {
        let join = plan.data.joined.contains(&map);
        Self {
            join: join.then(|| &plan.steps[map + 1]),
            made: AtomicUsize::new(0),
        }
    }

    /// Count a part. The threads of a parallel map share the count.
    #[inline(always)]
    pub(super) fn add(&self, part: &Scalar) -> Result<(), ExecutionFailure> {
        self.join.map_or(Ok(()), |step| self.count(step, part))
    }

    fn count(&self, step: &Step, part: &Scalar) -> Result<(), ExecutionFailure> {
        let len = super::value_ops::linear_len(part);
        // Only a range has more, without a list. The join names it.
        if len > LONGEST {
            return Ok(());
        }
        let made = self.made.fetch_add(len, Ordering::Relaxed) + len;
        if made <= LONGEST {
            return Ok(());
        }
        Err(joined(step, "at least ", made))
    }
}

fn check(step: &Step, found: Option<Long>) -> Result<(), ExecutionFailure> {
    let operation = step.op.name();
    found.map_or(Ok(()), |range| {
        Err(resources::at(step, operation, too_long(operation, range)))
    })
}

/// Refuse a sequence that is too long for a list.
pub(super) fn check_list(step: &Step, value: &Scalar) -> Result<(), ExecutionFailure> {
    match value {
        Scalar::Seq(items) => check(step, long(items)),
        _ => Ok(()),
    }
}

/// Refuse the input of an operation that makes one item for each of its items.
pub(super) fn check_output(step: &Step, value: &Scalar) -> Result<(), ExecutionFailure> {
    let Scalar::Seq(items) = value else {
        return Ok(());
    };
    let Some(range) = long(items) else {
        return Ok(());
    };
    let operation = step.op.name();
    let message = format!(
        "{operation} over {} would make a list of up to {} items, more than the limit of {LONGEST}; fold and foldWhile make no list",
        written(range),
        range.1
    );
    Err(resources::at(
        step,
        operation,
        refusal(operation, range.1, message),
    ))
}

fn check_slots(
    step: &Step,
    slots: &[(usize, bool)],
    values: &[Scalar],
) -> Result<(), ExecutionFailure> {
    slots.iter().try_for_each(|&(slot, deep)| {
        if deep {
            check(step, long_in(&values[slot]))
        } else {
            check_list(step, &values[slot])
        }
    })
}

/// Whether a value of this type can hold a sequence of whole numbers.
fn holds(kind: &Kind) -> bool {
    match kind {
        Kind::Seq(item) => item.whole() || holds(item),
        Kind::Map(_, item) | Kind::Option(item) => holds(item),
        Kind::Result(a, b) | Kind::Transition(a, b) => holds(a) || holds(b),
        Kind::Tuple(items) => items.iter().any(holds),
        Kind::Record(fields) => fields.iter().any(|(_, kind)| holds(kind)),
        // Their cases can have any payload.
        Kind::Nominal(_) | Kind::Applied(..) => true,
        _ => false,
    }
}

/// The slots that a step reads as lists.
fn lists(step: &Step, kinds: &[Kind]) -> Vec<(usize, bool)> {
    let every = |deep: bool| {
        let slots = std::iter::once(step.src).chain(step.op.operands());
        slots.map(|slot| (slot, deep)).collect()
    };
    match &step.op {
        // These read a range as it is, or give at most as many items as they
        // have for another operand.
        ScalarOp::Text(
            TextOp::Length | TextOp::Index | TextOp::Slice | TextOp::Filter | TextOp::Reduce(_),
            _,
        ) => vec![],
        ScalarOp::Text(TextOp::BadSegmentOffset, [Some(offsets), _]) => vec![(*offsets, false)],
        ScalarOp::Text(TextOp::Sort | TextOp::SortBy | TextOp::Reverse, _)
        | ScalarOp::Elementwise(..) => every(false),
        // Only the items of the parts are read. Looking into lists of lists
        // here would take longer with every append.
        ScalarOp::Text(TextOp::ConcatSeq, _) => match &kinds[step.src] {
            Kind::Seq(part) if matches!(&**part, Kind::Seq(item) if item.whole()) => {
                vec![(step.src, true)]
            }
            _ => vec![],
        },
        // The same for a table: only its keys are read.
        ScalarOp::Text(TextOp::Table(op), [key, _]) if *op != TableOp::SerializeSorted => {
            let source = match &kinds[step.src] {
                Kind::Map(..) | Kind::Set(_) => None,
                Kind::Seq(entry) => match &**entry {
                    Kind::Tuple(pair) if !pair.first().is_some_and(holds) => None,
                    _ => Some(step.src),
                },
                _ => Some(step.src),
            };
            source
                .into_iter()
                .chain(*key)
                .map(|slot| (slot, true))
                .collect()
        }
        ScalarOp::Interpolate(parts) => parts
            .iter()
            .filter_map(|part| match part {
                Interpolation::Value(slot) => Some((*slot, true)),
                Interpolation::Text(_) => None,
            })
            .collect(),
        ScalarOp::Text(..)
        | ScalarOp::Host(..)
        | ScalarOp::ArrayCall(..)
        | ScalarOp::Near { .. } => every(true),
        // The items of the parts are only copied.
        _ => vec![],
    }
}

/// A range whose list only one sum or product reads.
#[derive(Clone, Copy, Debug)]
pub(super) struct Made {
    /// The first step that makes the list, its slot, and the last copy of it.
    pub(super) start: usize,
    pub(super) list: usize,
    pub(super) end: usize,
    pub(super) count: usize,
    pub(super) low: Option<usize>,
}

impl Plan {
    /// The range that step `index` reads, if nothing else does.
    pub(super) fn made_for(&self, index: usize) -> Option<Made> {
        // The result of a library function has a slot of its own.
        let end = self.steps[index].src;
        let mut list = end;
        let copied = |slot: usize| {
            let step = &self.steps[slot.checked_sub(1)?];
            let same = self.slots[step.src] == self.slots[slot];
            (matches!(step.op, ScalarOp::Ascribe(_, None)) && same).then_some(step.src)
        };
        while let Some(source) = copied(list) {
            list = source;
        }
        let made = self.ranges.iter().enumerate().find_map(|(start, note)| match *note {
            Note::Range {
                count,
                low,
                end: slot,
            } if slot == list => Some(Made {
                start,
                list,
                end,
                count,
                low,
            }),
            _ => None,
        })?;
        // Only copies may follow the list.
        let copies = list..end;
        if !copies.clone().all(|at| copied(at + 1).is_some()) {
            return None;
        }
        let found = |slot: usize| (list..=end).contains(&slot);
        let reads = |(at, step): (usize, &Step)| {
            let results = step.op.nested().into_iter().map(|block| block.result);
            let read = super::flow::operands(step).chain(results).any(found);
            read && at != index && !copies.contains(&at)
        };
        let read = self.steps.iter().enumerate().any(reads);
        let published = self.outputs.iter().any(|&(_, slot)| found(slot));
        (!read && !published).then_some(made)
    }

    /// Empty if the program has no ranges.
    /// Where the library makes a range: the first step, the slot of the count and
    /// the step after the last. `None` if there is nothing to note anywhere.
    pub(super) fn library_ranges(
        &self,
        linked: &LinkedTypes,
    ) -> Option<Vec<(usize, (usize, usize))>> {
        let mut found: Vec<_> = self
            .regions
            .iter()
            .filter(|region| {
                (linked.helpers.get(&region.name)).is_some_and(|helper| helper.offsets())
            })
            // The check of the argument comes right before the body.
            .map(|region| (region.body, (region.body, region.end)))
            .collect();
        let mut calls = linked.returns;
        for (i, step) in self.steps.iter().enumerate() {
            if let ScalarOp::Recurse(callee, args) = &step.op {
                calls = true;
                if let ([count], true) = (&args[..], callee.offsets()) {
                    found.push((i, (*count, i + 1)));
                }
            }
        }
        (!found.is_empty() || calls).then_some(found)
    }

    /// The same as [`Self::library_ranges`] found, from the notes.
    pub(super) fn made_ranges(&self) -> Option<Vec<(usize, (usize, usize))>> {
        let found = self.ranges.iter().enumerate().filter_map(|(at, note)| {
            let &Note::Range { count, low, end } = note else {
                return None;
            };
            Some((at, (count, if low.is_some() { end - 3 } else { end })))
        });
        (!self.ranges.is_empty()).then(|| found.collect())
    }

    /// Notes for each step, or none at all.
    pub(super) fn range_notes(&self, made: Option<Vec<(usize, (usize, usize))>>) -> Vec<Note> {
        let Some(found) = made else {
            return vec![];
        };
        let mut notes = vec![Note::Nothing; self.steps.len()];
        for (i, step) in self.steps.iter().enumerate() {
            let mut lists = lists(step, &self.slots);
            lists.retain(|(slot, _)| holds(&self.slots[*slot]));
            if !lists.is_empty() {
                notes[i] = Note::Lists(lists);
            } else if let Some(value) = self.contains_value(step) {
                notes[i] = Note::Contains(value);
            }
        }
        for (start, (count, end)) in found {
            let shifted = self.shifted(end);
            notes[start] = Note::Range {
                count,
                low: shifted,
                end: if shifted.is_some() { end + 3 } else { end },
            };
        }
        notes
    }

    /// The slot of `low`, if `map(offset ↦ low + offset, …)` of the sequence
    /// in slot `end` follows.
    fn shifted(&self, end: usize) -> Option<usize> {
        let [item, add, map] = self.steps.get(end..end + 3)? else {
            return None;
        };
        let (ScalarOp::MapItem, ScalarOp::Binary(Binary::Add, offset)) = (&item.op, &add.op) else {
            return None;
        };
        let ScalarOp::Map {
            item,
            body,
            parallel: false,
        } = &map.op
        else {
            return None;
        };
        (map.src == end
            && *item == end + 1
            && *offset == end + 1
            && add.src <= end
            && body.steps == (end..end + 2)
            && body.result == end + 2
            && self.slots[end + 2].unbounded())
        .then_some(add.src)
    }

    /// The value that `foldWhile((_, item) ↦ if item = value then Stop(true)
    /// else Continue(false), false, items)` looks for, as `contains` does.
    fn contains_value(&self, step: &Step) -> Option<usize> {
        let ScalarOp::Repeat(repeat) = &step.op else {
            return None;
        };
        let Kind::Seq(element) = &self.slots[step.src] else {
            return None;
        };
        let op = |slot: usize| Some(&self.steps.get(slot.checked_sub(1)?)?.op);
        let bool_at = |slot: usize| match op(slot)? {
            ScalarOp::Constant(Scalar::Bool(value), _) => Some(*value),
            _ => None,
        };
        // Names and checks of the same type do not change a value.
        let origin = |mut slot: usize| {
            while let Some(ScalarOp::Ascribe(..)) = op(slot)
                && self.slots[slot] == self.slots[self.steps[slot - 1].src]
            {
                slot = self.steps[slot - 1].src;
            }
            slot
        };
        if repeat.kind != Repetition::FoldWhile || !element.unbounded() || bool_at(repeat.seed?)? {
            return None;
        }
        let ScalarOp::Select { arms } = op(repeat.body.result)? else {
            return None;
        };
        for (arm, stops) in arms.iter().zip([true, false]) {
            let ScalarOp::Transition { stop } = op(arm.result)? else {
                return None;
            };
            let value = self.steps[arm.result - 1].src;
            if *stop != stops || arm.steps.len() != 2 || bool_at(value)? != stops {
                return None;
            }
        }
        let test = self.steps[repeat.body.result - 1].src;
        let ScalarOp::Binary(Binary::Equal, right) = op(test)? else {
            return None;
        };
        let (left, right) = (origin(self.steps[test - 1].src), origin(*right));
        let value = if left == repeat.item? { right } else { left };
        let known = repeat.body.steps.start;
        // Nothing else in the body can fail or have an effect.
        let plain = self.steps[repeat.body.steps.start..arms[0].steps.start]
            .iter()
            .all(|step| {
                matches!(
                    step.op,
                    ScalarOp::LoopInput { .. }
                        | ScalarOp::Ascribe(..)
                        | ScalarOp::Constant(..)
                        | ScalarOp::Binary(Binary::Equal, _)
                )
            });
        ((left == repeat.item? || right == repeat.item?)
            && value <= known
            && self.slots[value].whole()
            && plain)
            .then_some(value)
    }

    /// Whether the range that a loop searches has the value, if step `i` is a
    /// loop that only finds that out.
    pub(super) fn range_contains(&self, i: usize, run: &Evaluation<'_, '_, '_>) -> Option<bool> {
        let Some(Note::Contains(value)) = self.ranges.get(i) else {
            return None;
        };
        let (Scalar::Seq(items), Scalar::Int(value)) =
            (&run.values[self.steps[i].src], &run.values[*value])
        else {
            return None;
        };
        // The loop itself answers for a larger number.
        let value = value.word_or_error().ok()?;
        let (start, len) = items.as_range()?;
        let observed = !run.optimize && len <= SHOWN;
        (!observed).then(|| len > 0 && (start..=start + (len - 1) as i64).contains(&value))
    }

    /// Whether `enter_noted` has something to do at step `i`.
    #[inline(always)]
    pub(super) fn noted(&self, i: usize) -> bool {
        matches!(
            self.ranges.get(i),
            Some(Note::Range { .. } | Note::Lists(_))
        )
    }

    /// If step `i` makes a list of a range that is too long, stop. If the code
    /// of a range starts there, make its value and return the step to go on
    /// with. None means to run the step as usual.
    #[inline(never)]
    pub(super) fn enter_noted<const RECORD: bool>(
        &self,
        i: usize,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Option<usize>, Exit> {
        let (count, low, end) = match &self.ranges[i] {
            &Note::Range { count, low, end } => (count, low, end),
            Note::Lists(slots) => {
                if let Err(failure) = check_slots(&self.steps[i], slots, &run.values) {
                    if RECORD {
                        record(ScalarEvent::Expression(i, Progress::Enter(None)));
                    }
                    self.finish_step::<RECORD>(i, Err(failure.into()), run, record)?;
                }
                return Ok(None);
            }
            _ => return Ok(None),
        };
        let number = |slot: Option<usize>| match slot.map(|slot| &run.values[slot]) {
            None => Some(0),
            Some(Scalar::Int(value)) => value.word_or_error().ok(),
            Some(_) => unreachable!("checked Int range"),
        };
        let start = number(low);
        let len = match &run.values[count] {
            Scalar::Int(count) if count.sign() < 0 => return Ok(None),
            Scalar::Int(count) => count.word_or_error().ok().map(|count| count as usize),
            _ => unreachable!("checked Int range"),
        };
        let items = match (start, len) {
            (Some(start), Some(len)) => Items::range(start, len, Scalar::int),
            _ => None,
        };
        let (Some(items), Some(len)) = (items, len) else {
            // The library makes a list of it, by doubling.
            if len.is_some_and(|len| len <= LONGEST_LARGE) {
                return Ok(None);
            }
            let step = &self.steps[i];
            let failure = resources::at(step, "range", too_wide(len));
            if RECORD {
                record(ScalarEvent::Expression(i, Progress::Enter(None)));
            }
            self.finish_step::<RECORD>(i, Err(failure.into()), run, record)?;
            return Ok(None);
        };
        if !run.optimize && len <= SHOWN {
            return Ok(None);
        }
        if RECORD {
            record(ScalarEvent::Expression(end - 1, Progress::Enter(None)));
        }
        self.finish_step::<RECORD>(end - 1, Ok(Scalar::Seq(items)), run, record)?;
        Ok(Some(end))
    }
}

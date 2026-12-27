use super::integer::{self, Integer};
use super::value_ops::{segment_offset as offset, valid_segment_offsets};
use super::{Block, Evaluation, Exit, Kind, Plan, Scalar, collections};
use crate::{ExecutionFailure, FailureClass, observe::coverage::ScalarEvent};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Repetition {
    Fold,
    Scan,
    Iterate,
    FoldWhile,
    LoopFuel,
    LoopDecreasing,
    For,
    SegmentReduce,
    SegmentScan,
}

impl Repetition {
    pub(crate) fn named(name: &str) -> Option<Self> {
        Some(match name {
            "fold" => Self::Fold,
            "scan" => Self::Scan,
            "iterate" => Self::Iterate,
            "foldWhile" => Self::FoldWhile,
            "reduceSegments" => Self::SegmentReduce,
            "scanSegments" => Self::SegmentScan,
            "loopFuel" => Self::LoopFuel,
            "loopDecreasing" => Self::LoopDecreasing,
            _ => return None,
        })
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Fold => "fold",
            Self::Scan => "scan",
            Self::Iterate => "iterate",
            Self::FoldWhile => "foldWhile",
            Self::LoopFuel => "loopFuel",
            Self::LoopDecreasing => "loopDecreasing",
            Self::For => "for",
            Self::SegmentReduce => "reduceSegments",
            Self::SegmentScan => "scanSegments",
        }
    }

    pub(crate) fn segmented(self) -> bool {
        matches!(self, Self::SegmentReduce | Self::SegmentScan)
    }

    pub(crate) fn arity(self) -> usize {
        match self {
            Self::SegmentReduce | Self::SegmentScan => 4,
            _ => 3,
        }
    }

    pub(super) fn collects(self) -> bool {
        self == Self::Scan || self.segmented()
    }

    pub(crate) fn takes_count(self) -> bool {
        matches!(self, Self::Iterate | Self::LoopFuel)
    }

    pub(super) fn takes_transition(self) -> bool {
        matches!(
            self,
            Self::FoldWhile | Self::LoopFuel | Self::LoopDecreasing
        )
    }

    pub(super) fn kind(
        self,
        input: &Kind,
        offsets: Option<&Kind>,
        state: Option<&Kind>,
        result: &Kind,
    ) -> Result<Kind, String> {
        let operation = self.name();
        input.require_public(operation)?;
        if let Some(offsets) = offsets {
            offsets.require_public(operation)?;
            if !matches!(input, Kind::Seq(_)) || !integer_offsets(offsets) {
                return Err(format!(
                    "{operation} expects Seq Int offsets and flat Seq values"
                ));
            }
        }
        if self == Self::Iterate && !input.whole() {
            return Err(format!("iterate needs an Int count, got {input}"));
        }
        if self == Self::LoopFuel && !input.whole() {
            return Err(format!("{operation} needs an Int, got {input}"));
        }
        if self == Self::For {
            return if *result == Kind::Unit {
                Ok(Kind::Unit)
            } else {
                Err(format!("for body must return Unit, got {result}"))
            };
        }
        let state = state.expect("stateful repetition");
        let (next, stop) = if self.takes_transition() {
            result.require_public(operation)?;
            let Kind::Transition(next, stop) = result else {
                let stop = if self == Self::FoldWhile { "state" } else { "result" };
                return Err(format!(
                    "{operation} step must return Continue(state) or Stop({stop}), got {result}"
                ));
            };
            (next.as_ref(), stop.as_ref())
        } else {
            (result, &Kind::Bottom)
        };
        // It returns the state as well if the items run out before a Stop.
        if self == Self::FoldWhile && !state.accepts(stop) {
            return Err(format!(
                "foldWhile returns its state if no step stops, so Stop needs {state}, got {stop}"
            ));
        }
        if !state.accepts(next) {
            return Err(format!(
                "{operation} state type must be invariant: seed has type {state}, step returns {next}"
            ));
        }
        Ok(match self {
            kind if kind.collects() => Kind::seq(state.clone()),
            Self::LoopFuel => Kind::result(state.stopped(stop), state.clone()),
            Self::LoopDecreasing => state.stopped(stop),
            _ => state.clone(),
        })
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Repeat {
    pub kind: Repetition,
    pub seed: Option<usize>,
    pub offsets: Option<usize>,
    pub state: Option<usize>,
    pub item: Option<usize>,
    /// Of `loopDecreasing`: the slots of the size of the round before and of this
    /// one. The source of the step is what the first round finds there, below zero.
    pub size: Option<(usize, usize)>,
    pub body: Block,
}

pub(super) fn integer_offsets(kind: &Kind) -> bool {
    matches!(kind, Kind::Seq(element) if element.integer())
}

/// Progress at the boundary between ordered callback invocations. The
/// callback's current arguments live in scalar slots, not in this cursor.
pub(super) struct Cursor {
    index: u64,
    count: u64,
    segment: usize,
    output: Vec<Scalar>,
}

pub(super) enum Advance {
    Invoke,
    Done(Scalar),
}

impl Cursor {
    pub(super) fn new(
        step: &super::Step,
        repeat: &Repeat,
        run: &mut Evaluation<'_, '_, '_>,
    ) -> Result<Self, Exit> {
        let values = &run.values;
        if repeat.kind.collects() {
            super::ranges::check_output(step, &values[step.src])?;
        }
        if let Some(id) = repeat.offsets {
            super::ranges::check_list(step, &values[id])?;
        }
        let count = match &values[step.src] {
            // The size ends this loop, and it has no other limit.
            _ if repeat.size.is_some() => u64::MAX,
            Scalar::Int(n) => u64::try_from(n.word_or_error()?).map_err(|_| {
                let what = match repeat.kind {
                    Repetition::LoopFuel => "loopFuel budget",
                    _ => "iterate count",
                };
                failure(step, format!("{what} must be nonnegative"))
            })?,
            Scalar::Seq(items) => items.len() as u64,
            Scalar::Dense { shape, .. } => shape[0] as u64,
            _ => unreachable!("checked repetition input"),
        };
        if let Some(id) = repeat.offsets {
            let offsets = offsets(&values[id]);
            if !valid_segment_offsets(offsets, count as usize) {
                return Err(failure(step, "expected valid segment offsets".into()).into());
            }
        }
        let capacity = match repeat.kind {
            Repetition::Scan if run.meter.tracks_memory() => Some(count as usize),
            Repetition::SegmentScan => Some(count as usize),
            Repetition::SegmentReduce => Some(offsets(&values[repeat.offsets.unwrap()]).len() - 1),
            _ => None,
        };
        if let Some(capacity) = capacity {
            run.meter.allocate(step, super::limits::buffer(capacity))?;
        }
        Ok(Self {
            index: 0,
            count,
            segment: 1,
            output: Vec::with_capacity(capacity.unwrap_or(0)),
        })
    }

    pub(super) fn start(
        &mut self,
        step: &super::Step,
        repeat: &Repeat,
        run: &mut Evaluation<'_, '_, '_>,
        state: Scalar,
        recycle: bool,
    ) -> Result<Advance, Exit> {
        self.next(step, repeat, run, state, false, recycle)
    }

    pub(super) fn complete(
        &mut self,
        step: &super::Step,
        repeat: &Repeat,
        plan: &Plan,
        run: &mut Evaluation<'_, '_, '_>,
        recycle: bool,
    ) -> Result<Advance, Exit> {
        let next = &run.values[repeat.body.result];
        let (next, stop) = if repeat.kind.takes_transition() {
            let Scalar::Transition { stop, state } = next else {
                unreachable!("checked transition");
            };
            (state.as_ref(), *stop)
        } else {
            (next, false)
        };
        if let Some(id) = repeat.seed {
            let state = &plan.slots[id];
            let actual = match &plan.slots[repeat.body.result] {
                Kind::Transition(_, kind) if stop => kind,
                Kind::Transition(kind, _) if repeat.kind.takes_transition() => kind,
                actual => actual,
            };
            // A Stop of another type has nothing to compare with.
            if state != actual && (!stop || state.accepts(actual)) {
                collections::check_value(next, state).map_err(|e| failure(step, e))?;
            }
        }
        let next = next.clone();
        self.index += 1;
        if matches!(repeat.kind, Repetition::Scan | Repetition::SegmentScan) {
            self.output.push(next.clone());
        }
        self.next(step, repeat, run, next, stop, recycle)
    }

    fn next(
        &mut self,
        step: &super::Step,
        repeat: &Repeat,
        run: &mut Evaluation<'_, '_, '_>,
        mut state: Scalar,
        stop: bool,
        recycle: bool,
    ) -> Result<Advance, Exit> {
        if let Some(id) = repeat.offsets {
            loop {
                let positions = offsets(&run.values[id]);
                let Some(end) = positions.get(self.segment) else {
                    break;
                };
                let end = offset(end).unwrap() as u64;
                if self.index == offset(&positions[self.segment - 1]).unwrap() as u64 {
                    // Empty segments are also distinct iteration entries.
                    run.enter_iteration(step)?;
                }
                if self.index < end {
                    break;
                }
                if repeat.kind == Repetition::SegmentReduce {
                    self.output.push(state.clone());
                }
                self.segment += 1;
                if self.segment < offsets(&run.values[id]).len()
                    && (self.index < self.count || repeat.kind == Repetition::SegmentReduce)
                {
                    state = seed(repeat, &run.values);
                }
            }
        }
        if stop || self.index == self.count {
            return Ok(Advance::Done(match repeat.kind {
                kind if kind.collects() => Scalar::Seq(std::mem::take(&mut self.output).into()),
                Repetition::LoopFuel if stop => Scalar::ok(state),
                Repetition::LoopFuel => Scalar::Result(Err(state.into())),
                _ => state,
            }));
        }
        run.enter_iteration(step)?;
        let values = &mut run.values;
        if let Some((previous, now)) = repeat.size {
            let from = if self.index == 0 { step.src } else { now };
            values[previous] = values[from].clone();
        }
        if let Some(id) = repeat.state {
            let previous = std::mem::replace(&mut values[id], state);
            if recycle {
                values[repeat.body.result] = previous;
            }
        }
        if let Some(id) = repeat.item {
            values[id] = collections::major_item(&values[step.src], self.index as usize)
                .expect("index is within repetition input");
        }
        Ok(Advance::Invoke)
    }

    /// Slots needed by the driver (as distinct from callback captures).
    pub(super) fn remaining_sources(
        &self,
        step: &super::Step,
        repeat: &Repeat,
        values: &[Scalar],
    ) -> impl Iterator<Item = usize> {
        let has_next_item = self.may_repeat() && repeat.item.is_some();
        let later_segment = repeat.offsets.is_some_and(|id| {
            let offsets = offsets(&values[id]);
            if repeat.kind == Repetition::SegmentScan {
                // Trailing empty segments contribute nothing to a scan.
                offset(&offsets[self.segment]).unwrap() < self.count as usize
            } else {
                self.segment + 1 < offsets.len()
            }
        });
        [
            has_next_item.then_some(step.src),
            repeat.offsets,
            repeat.seed.filter(|_| later_segment),
        ]
        .into_iter()
        .flatten()
    }

    pub(super) fn may_repeat(&self) -> bool {
        self.index + 1 < self.count
    }
}

fn offsets(value: &Scalar) -> &[Scalar] {
    let Scalar::Seq(offsets) = value else {
        unreachable!("checked offsets");
    };
    offsets
}

pub(super) fn seed(repeat: &Repeat, values: &[Scalar]) -> Scalar {
    repeat.seed.map_or(Scalar::Unit, |id| values[id].clone())
}

/// What a round of `loopDecreasing` that starts with the wrong size reports.
/// Native programs have the same words.
pub(super) const NEGATIVE_START: &str = "loopDecreasing initial measure must be nonnegative";
pub(super) const NOT_SMALLER: &str = "loop measure must decrease and remain nonnegative:";

/// The size of this round, if it is smaller than that of the round before.
/// Not a part of its caller, whose frame deep recursion repeats.
#[inline(never)]
pub(super) fn smaller(
    step: &super::Step,
    size: &Scalar,
    previous: &Scalar,
) -> Result<Scalar, Exit> {
    let (Scalar::Int(size), Scalar::Int(previous)) = (size, previous) else {
        unreachable!("checked size");
    };
    match (previous.sign() < 0, size.sign() < 0) {
        (true, true) => Err(failure(step, NEGATIVE_START.into()).into()),
        (false, true) => Err(not_smaller(step, previous, size)),
        (false, false) if size >= previous => Err(not_smaller(step, previous, size)),
        _ => Ok(Scalar::Int(size.clone())),
    }
}

fn not_smaller(step: &super::Step, previous: &Integer, size: &Integer) -> Exit {
    failure(step, format!("{NOT_SMALLER} {previous} → {size}")).into()
}

fn failure(step: &super::Step, message: String) -> ExecutionFailure {
    super::resources::at(
        step,
        step.op.name(),
        ExecutionFailure::new(FailureClass::Precondition, step.op.name(), message),
    )
}

impl Plan {
    pub(super) fn recycles_map(&self, repeat: &Repeat) -> bool {
        !self.has_secret_data
            && repeat.kind == Repetition::Fold
            && repeat.body.result.checked_sub(1).is_some_and(|i| {
                repeat.body.steps.contains(&i)
                    && matches!(self.steps[i].op, super::ScalarOp::Map { .. })
            })
    }

    pub(super) fn evaluate_repeat<const RECORD: bool>(
        &self,
        i: usize,
        repeat: &Repeat,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        let step = &self.steps[i];
        if let Some(kernel) = self.data.sorted_folds.get(&i)
            && self.data_optimizations(run)
        {
            run.tasks.check_cancelled()?;
            let (source, seed) = (&run.values[step.src], &run.values[repeat.seed.unwrap()]);
            if let Some(total) =
                kernel.evaluate(i, source, seed, &run.values, &mut run.fold_indexes)
            {
                return Ok(Scalar::int(total));
            }
        }
        if let Some(found) = self.range_contains(i, run) {
            return Ok(Scalar::Bool(found));
        }
        let mut cursor = Cursor::new(step, repeat, run)?;
        if let Some(&(site, op)) = self.data.segments.get(&i)
            && self.data_optimizations(run)
        {
            let mut prefixes = cursor.output;
            let offsets = offsets(&run.values[repeat.offsets.unwrap()]);
            let (Scalar::Seq(items), Scalar::Int(seed)) =
                (&run.values[step.src], seed(repeat, &run.values))
            else {
                unreachable!("checked Int segmented kernel");
            };
            let sized = self.slots[site + 1] == Kind::I64;
            let mut start = 0;
            for end in offsets[1..].iter().map(|value| offset(value).unwrap()) {
                let mut state = seed.clone();
                for item in &items[start..end] {
                    run.tasks.check_cancelled()?;
                    let Scalar::Int(item) = item else {
                        unreachable!("checked Int segment item");
                    };
                    let next = if sized {
                        integer::sized_arithmetic(op, &state, item)
                    } else {
                        integer::arithmetic(op, &state, item)
                    };
                    state = next.map_err(|error| self.steps[site].failure(error))?;
                    if repeat.kind == Repetition::SegmentScan {
                        prefixes.push(Scalar::Int(state.clone()));
                    }
                }
                if repeat.kind == Repetition::SegmentReduce {
                    prefixes.push(Scalar::Int(state));
                }
                start = end;
            }
            return Ok(Scalar::Seq(prefixes.into()));
        }
        // Only recycle a map result defined by this iteration. A returned
        // capture can be an earlier slot outside the body, even another map.
        let recycle = run.optimize && self.recycles_map(repeat);
        let state = seed(repeat, &run.values);
        self.release(i, run);
        let mut next = cursor.start(step, repeat, run, state, recycle)?;
        loop {
            match next {
                Advance::Done(value) => return Ok(value),
                Advance::Invoke => {
                    self.evaluate_steps::<RECORD>(repeat.body.steps.clone(), run, record)?;
                    next = cursor.complete(step, repeat, self, run, recycle)?;
                }
            }
        }
    }
}

super::stored::stored! { struct Repeat { kind, seed, offsets, state, item, size, body } }
super::stored::stored! {
    enum Repetition {
        Fold, Scan, Iterate, FoldWhile, LoopFuel, LoopDecreasing, For, SegmentReduce, SegmentScan,
    }
}

use super::{Block, Evaluation, Exit, Kind, Plan, Scalar, collections};
use crate::{ExecutionFailure, FailureClass, observe::coverage::ScalarEvent};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Repetition {
    Fold,
    Scan,
    Iterate,
    FoldWhile,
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
            _ => return None,
        })
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Fold => "fold",
            Self::Scan => "scan",
            Self::Iterate => "iterate",
            Self::FoldWhile => "foldWhile",
            Self::For => "for",
            Self::SegmentReduce => "reduceSegments",
            Self::SegmentScan => "scanSegments",
        }
    }

    pub(crate) fn segmented(self) -> bool {
        matches!(self, Self::SegmentReduce | Self::SegmentScan)
    }

    pub(crate) fn arity(self) -> usize {
        if self.segmented() { 4 } else { 3 }
    }

    pub(super) fn collects(self) -> bool {
        self == Self::Scan || self.segmented()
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
        if self == Self::Iterate && !input.integer() {
            return Err(format!("iterate needs an Int count, got {input}"));
        }
        if self == Self::For {
            return if *result == Kind::Unit {
                Ok(Kind::Unit)
            } else {
                Err(format!("for body must return Unit, got {result}"))
            };
        }
        let state = state.expect("stateful repetition");
        let next = if self == Self::FoldWhile {
            result.require_public(operation)?;
            let Kind::Transition(next) = result else {
                return Err(format!(
                    "foldWhile step must return Continue(state) or Stop(state), got {result}"
                ));
            };
            next.as_ref()
        } else {
            result
        };
        if !state.accepts(next) {
            return Err(format!(
                "{operation} state type must be invariant: seed has type {state}, step returns {next}"
            ));
        }
        Ok(if self.collects() {
            Kind::seq(state.clone())
        } else {
            state.clone()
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
    pub body: Block,
}

pub(super) fn integer_offsets(kind: &Kind) -> bool {
    matches!(kind, Kind::Seq(element) if element.integer())
}

fn offset(value: &Scalar) -> Option<usize> {
    let Scalar::Int(value) = value else {
        unreachable!("checked Int offset");
    };
    usize::try_from(*value).ok()
}

/// An empty offset buffer and a wrong final offset are checked separately.
pub(super) fn invalid_offset(offsets: &[Scalar], len: usize) -> Option<usize> {
    let mut previous = 0;
    for (index, value) in offsets.iter().enumerate() {
        match offset(value) {
            Some(at) if at >= previous && at <= len && (index != 0 || at == 0) => {
                previous = at;
            }
            _ => return Some(index),
        }
    }
    None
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
        let failure = |message: String| {
            let mut failure =
                ExecutionFailure::new(FailureClass::Precondition, repeat.kind.name(), message);
            failure.declaration = step.origin.clone().map(Box::new);
            failure.call = step.call.clone().map(Box::new);
            failure
        };
        let input = run.values[step.src].clone();
        let count = match &input {
            Scalar::Int(n) => u64::try_from(*n)
                .map_err(|_| failure("iterate count must be nonnegative".into()))?,
            Scalar::Seq(items) => items.len() as u64,
            Scalar::Dense { shape, .. } => shape[0] as u64,
            _ => unreachable!("checked repetition input"),
        };
        let seed = repeat
            .seed
            .map_or(Scalar::Unit, |id| run.values[id].clone());
        let offsets = if let Some(id) = repeat.offsets {
            let Scalar::Seq(offsets) = &run.values[id] else {
                unreachable!("checked offsets");
            };
            // Also protect direct scalar lowering, which does not link the
            // private Tessera wrapper or check its opaque constructor.
            if invalid_offset(offsets, count as usize).is_some()
                || offsets.last().and_then(offset) != Some(count as usize)
            {
                return Err(failure("expected valid segment offsets".into()).into());
            }
            Some(offsets.clone())
        } else {
            None
        };
        let mut prefixes = match repeat.kind {
            Repetition::SegmentScan => Vec::with_capacity(count as usize),
            Repetition::SegmentReduce => Vec::with_capacity(offsets.as_ref().unwrap().len() - 1),
            _ => Vec::new(),
        };
        // Only recycle a map result defined by this iteration. A returned
        // capture can be an earlier slot outside the body, even another map.
        let result = repeat.body.result;
        let recycle =
            !RECORD && !run.reference && run.output.is_none() && self.recycles_map(repeat);
        let mut state = seed.clone();
        let mut advance = |index, state: &mut Scalar| -> Result<bool, Exit> {
            if let Some(id) = repeat.state {
                let previous =
                    std::mem::replace(&mut run.values[id], std::mem::replace(state, Scalar::Unit));
                if recycle {
                    // The current state remains readable throughout the
                    // callback. Offer only the older state to the next map.
                    run.values[result] = previous;
                }
            }
            if let Some(id) = repeat.item {
                run.values[id] = collections::major_item(&input, index as usize)
                    .expect("index is within repetition input");
            }
            self.evaluate_steps::<RECORD>(repeat.body.steps.clone(), run, record)?;
            let next = &run.values[repeat.body.result];
            let (next, stop) = match repeat.kind {
                Repetition::FoldWhile => {
                    let Scalar::Transition { stop, state } = next else {
                        unreachable!("checked transition");
                    };
                    (state.as_ref(), *stop)
                }
                _ => (next, false),
            };
            if let Some(id) = repeat.seed {
                let actual = match &self.slots[repeat.body.result] {
                    Kind::Transition(kind) if repeat.kind == Repetition::FoldWhile => kind,
                    actual => actual,
                };
                if &self.slots[id] != actual {
                    collections::check_value(next, &self.slots[id]).map_err(failure)?;
                }
            }
            *state = next.clone();
            Ok(stop)
        };
        if let Some(offsets) = offsets {
            let mut start = 0;
            for end in offsets[1..]
                .iter()
                .map(|value| offset(value).unwrap() as u64)
            {
                state = seed.clone();
                for index in start..end {
                    advance(index, &mut state)?;
                    if repeat.kind == Repetition::SegmentScan {
                        prefixes.push(state.clone());
                    }
                }
                if repeat.kind == Repetition::SegmentReduce {
                    prefixes.push(state.clone());
                }
                start = end;
            }
        } else {
            for index in 0..count {
                let stop = advance(index, &mut state)?;
                if repeat.kind == Repetition::Scan {
                    prefixes.push(state.clone());
                }
                if stop {
                    break;
                }
            }
        }
        Ok(if repeat.kind.collects() {
            Scalar::Seq(prefixes.into())
        } else {
            state
        })
    }
}

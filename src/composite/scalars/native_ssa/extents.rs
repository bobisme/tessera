//! Extents that a declared type fixes. The interpreter compares each one with
//! the value in `check_value`. Here the lowering has to decide each of them:
//! the types prove it, a [`Check`] compares it at run time, or the build is
//! refused. [`settle`] counts them again without looking at the decisions, so
//! an extent that a decision forgets is an internal error, never a program
//! that ignores it.
use super::{
    super::{Kind, Plan, ScalarOp, TextOp, streams::StreamOp, tables::TableOp},
    aggregate::{Case, Shape},
    layouts::Layouts,
};
use crate::composite::scalars::patterns::SumCase;
use crate::native_ssa::SiteId;
use std::borrow::Cow;
use std::collections::BTreeMap;

pub(super) const REFUSED: &str = "this fixed extent cannot be compared at run time yet";
const FORGOTTEN: &str = "internal error: a declared extent was neither proved nor compared";

/// Ends the message of a site whose lanes are a length and its extent.
pub(super) const SHAPE: &str = "shape [..]";

/// What a length has to equal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Extent {
    Fixed(i64),
    /// The length of a lane of an argument of the entry, which names it.
    Input {
        argument: usize,
        lane: usize,
    },
}

/// One comparison, or one loop of comparisons.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Part {
    pub(super) lane: usize,
    /// The tag lanes around it and the case that each must select.
    pub(super) when: Vec<(usize, usize)>,
    pub(super) test: Test,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Test {
    Length(Extent),
    /// Every item of a collection in order. The lanes are those of its row.
    Items {
        row: usize,
        parts: Vec<Part>,
    },
}

/// The comparisons of one value, in the order of the interpreter.
pub(super) struct Check {
    /// The slot whose lanes are compared, unless they are the entry's result.
    pub(super) slot: Option<usize>,
    pub(super) parts: Vec<Part>,
    pub(super) mismatch: SiteId,
    /// Reports a row that its own collection does not have.
    pub(super) invalid: SiteId,
}

/// The names of extents in a value: the product fields that lead to a dense
/// value, then the axis.
pub(super) type Names = BTreeMap<(Vec<usize>, usize), Extent>;

/// A value that the interpreter compares with a declared type.
pub(super) struct Demand<'a> {
    pub(super) slot: usize,
    pub(super) actual: &'a Kind,
    pub(super) expected: Cow<'a, Kind>,
}

/// Every comparison that a step makes before or after its own work.
///
/// Most of the operations that compare nothing return a value under the type
/// it already had: `spawn`, `join` and `scope` too, whose types come from the
/// result of their body. `send` does not. It accepts a message of an unknown
/// extent where the type of the channel fixes one, and `receive` returns that
/// message under the channel's type. A program with such a channel is refused
/// (`concurrency::uncompared`) until `send` compares it, which is bn-153bj.
pub(super) fn demands(plan: &Plan, index: usize) -> Vec<Demand<'_>> {
    let step = &plan.steps[index];
    let result = &plan.slots[index + 1];
    let demand = |slot: usize, expected| Demand {
        slot,
        actual: &plan.slots[slot],
        expected,
    };
    let next = |slot: usize| match &plan.slots[slot] {
        Kind::Transition(state) => state,
        state => state,
    };
    match &step.op {
        ScalarOp::Ascribe(..) | ScalarOp::ToSeq => vec![demand(step.src, Cow::Borrowed(result))],
        ScalarOp::Construct(ctor, args) => args
            .iter()
            .zip(&ctor.checked_payload)
            .map(|(&slot, expected)| demand(slot, Cow::Borrowed(expected)))
            .collect(),
        ScalarOp::RecordUpdate(updates) => updates
            .iter()
            .map(|(key, slot)| {
                let (_, field) = plan.slots[step.src].field(key).expect("typed update");
                demand(*slot, Cow::Borrowed(field))
            })
            .collect(),
        ScalarOp::Collection(items) => match result {
            Kind::Seq(item) => items
                .iter()
                .map(|&slot| demand(slot, Cow::Borrowed(&**item)))
                .collect(),
            // The parser counted the items of a literal with a fixed extent.
            _ => vec![],
        },
        ScalarOp::Text(TextOp::Table(op), [_, Some(value)]) => match (op, result) {
            (TableOp::MapInsert, Kind::Map(_, expected)) => {
                vec![demand(*value, Cow::Borrowed(&**expected))]
            }
            (TableOp::StoreOptionalEntry, Kind::Map(_, expected)) => {
                vec![demand(*value, Cow::Owned(Kind::Option(expected.clone())))]
            }
            _ => vec![],
        },
        ScalarOp::Repeat(repeat) => repeat
            .seed
            .map(|seed| Demand {
                slot: repeat.body.result,
                actual: next(repeat.body.result),
                expected: Cow::Borrowed(&plan.slots[seed]),
            })
            .into_iter()
            .collect(),
        ScalarOp::TryFold { seed, body, .. } => vec![Demand {
            slot: body.result,
            actual: match result {
                Kind::Result(ok, _) => ok,
                other => other,
            },
            expected: Cow::Borrowed(&plan.slots[*seed]),
        }],
        ScalarOp::Stream(StreamOp::Unfold(region)) => {
            let next = &plan.slots[region.body.result];
            let actual = match next {
                Kind::Option(pair) => match &**pair {
                    Kind::Tuple(pair) => pair.last().unwrap_or(next),
                    _ => next,
                },
                _ => next,
            };
            vec![Demand {
                slot: region.body.result,
                actual,
                expected: Cow::Borrowed(&plan.slots[region.argument]),
            }]
        }
        // The interpreter compares no declared extent in these. An array call
        // has its own signature, and an array build proves or compares it.
        ScalarOp::Argument(_)
        | ScalarOp::Constant(..)
        | ScalarOp::Product(..)
        | ScalarOp::Field(_)
        | ScalarOp::MatchProject(_)
        | ScalarOp::Match(_)
        | ScalarOp::Unary(_)
        | ScalarOp::Binary(..)
        | ScalarOp::Elementwise(..)
        | ScalarOp::Text(..)
        | ScalarOp::Interpolate(_)
        | ScalarOp::Host(..)
        | ScalarOp::Task(..)
        | ScalarOp::TaskGroup(_)
        | ScalarOp::Channel(..)
        | ScalarOp::Origin(_)
        | ScalarOp::WithFile { .. }
        | ScalarOp::ReadUpTo { .. }
        | ScalarOp::ArrayCall(..)
        | ScalarOp::Recurse(..)
        | ScalarOp::Sum(_)
        | ScalarOp::Stream(_)
        | ScalarOp::Boundary(_)
        | ScalarOp::Near { .. }
        | ScalarOp::ExpectFailure { .. }
        | ScalarOp::Contract { .. }
        | ScalarOp::MapErrInput
        | ScalarOp::MapErr { .. }
        | ScalarOp::Map { .. }
        | ScalarOp::ParSum
        | ScalarOp::MapItem
        | ScalarOp::FoldItem
        | ScalarOp::FoldState
        | ScalarOp::Select { .. }
        | ScalarOp::Logical { .. }
        | ScalarOp::Chain(_)
        | ScalarOp::LoopInput { .. }
        | ScalarOp::Transition { .. } => vec![],
    }
}

/// Whether a type fixes an extent at any depth.
pub(super) fn fixes(kind: &Kind) -> bool {
    declared(kind, &Names::new()) != 0
}

/// How many extents `check_value` compares in a value of this type. It does
/// not look inside a constructor, which compared its own payload.
fn declared(kind: &Kind, names: &Names) -> usize {
    fn fixed(kind: &Kind) -> usize {
        match kind {
            Kind::Dense(_, shape) => shape.iter().flatten().count(),
            Kind::Seq(item) | Kind::Map(_, item) | Kind::Option(item) | Kind::Transition(item) => {
                fixed(item)
            }
            Kind::Result(ok, error) => fixed(ok) + fixed(error),
            Kind::Tuple(items) => items.iter().map(fixed).sum(),
            Kind::Record(fields) => fields.iter().map(|(_, kind)| fixed(kind)).sum(),
            _ => 0,
        }
    }
    fixed(kind) + names.len()
}

struct Walk<'a> {
    layouts: &'a Layouts<'a>,
    names: &'a Names,
    proved: usize,
    compared: usize,
}

/// Decide every extent of `expected` for a value of the type `actual` whose
/// lanes have this shape.
pub(super) fn settle(
    layouts: &Layouts<'_>,
    expected: &Kind,
    actual: &Kind,
    shape: &Shape,
    names: &Names,
) -> Result<Vec<Part>, &'static str> {
    let total = declared(expected, names);
    if total == 0 {
        return Ok(vec![]);
    }
    let mut walk = Walk {
        layouts,
        names,
        proved: 0,
        compared: 0,
    };
    let mut parts = vec![];
    let path = Some(vec![]);
    walk.value(expected, actual, shape, 0, &[], path, &mut parts)?;
    if walk.proved + walk.compared != total {
        return Err(FORGOTTEN);
    }
    Ok(parts)
}

/// Whether a refusal is a mistake of the compiler.
pub(super) fn internal(why: &str) -> bool {
    why == FORGOTTEN
}

/// The refusal of a step or an entry whose check was not written.
pub(super) fn forgotten() -> &'static str {
    FORGOTTEN
}

impl Walk<'_> {
    /// `path` holds the fields from the root, until something else than a
    /// product lies between.
    #[allow(clippy::too_many_arguments)]
    fn value(
        &mut self,
        expected: &Kind,
        actual: &Kind,
        shape: &Shape,
        lane: usize,
        when: &[(usize, usize)],
        path: Option<Vec<usize>>,
        parts: &mut Vec<Part>,
    ) -> Result<(), &'static str> {
        // A value of the empty type does not exist.
        if *actual == Kind::Bottom {
            self.proved += declared(expected, &Names::new());
            return Ok(());
        }
        let inside = |shape: &Shape, case: SumCase| {
            let (tag, payload, range) = shape.alternative(&Case::Sum(case));
            let mut when = when.to_vec();
            when.push((lane, tag));
            (payload.clone(), lane + range.start, when)
        };
        match (expected, actual) {
            (Kind::Dense(_, axes), _) => {
                let known = match actual {
                    Kind::Dense(_, known) if known.len() == axes.len() => Some(known),
                    Kind::Seq(_) => None,
                    _ => return Err(REFUSED),
                };
                for (axis, &extent) in axes.iter().enumerate() {
                    let named = path
                        .as_ref()
                        .and_then(|path| self.names.get(&(path.clone(), axis)));
                    let extent = match (extent, named) {
                        (Some(extent), _) if known.is_some_and(|k| k[axis] == Some(extent)) => {
                            self.proved += 1;
                            continue;
                        }
                        (Some(extent), _) => {
                            Extent::Fixed(i64::try_from(extent).map_err(|_| REFUSED)?)
                        }
                        (None, Some(&extent)) => extent,
                        (None, None) => continue,
                    };
                    // One count travels with the cells, so only one axis.
                    if axes.len() != 1 {
                        return Err(REFUSED);
                    }
                    self.compared += 1;
                    parts.push(Part {
                        lane,
                        when: when.to_vec(),
                        test: Test::Length(extent),
                    });
                }
                Ok(())
            }
            (Kind::Option(expected), Kind::Option(actual)) => {
                let (shape, lane, when) = inside(shape, SumCase::Some);
                self.value(expected, actual, &shape, lane, &when, None, parts)
            }
            (Kind::Result(ok, error), Kind::Result(known_ok, known_error)) => {
                for (expected, actual, case) in [
                    (ok, known_ok, SumCase::Ok),
                    (error, known_error, SumCase::Err),
                ] {
                    let (shape, lane, when) = inside(shape, case);
                    self.value(expected, actual, &shape, lane, &when, None, parts)?;
                }
                Ok(())
            }
            (Kind::Tuple(expected), Kind::Tuple(actual)) if expected.len() == actual.len() => {
                let fields = expected.iter().zip(actual.iter());
                self.fields(fields, shape, lane, when, path, parts)
            }
            (Kind::Record(expected), Kind::Record(actual)) if expected.len() == actual.len() => {
                let fields = expected.iter().zip(actual.iter());
                let fields = fields.map(|((_, expected), (_, actual))| (expected, actual));
                self.fields(fields, shape, lane, when, path, parts)
            }
            (Kind::Seq(item), Kind::Seq(known) | Kind::Dense(known, _))
            | (Kind::Map(_, item), Kind::Map(_, known)) => {
                let before = self.compared;
                if declared(item, &Names::new()) == 0 {
                    return Ok(());
                }
                // Without a comparison the row may lack a layout.
                if proves(item, known) {
                    self.proved += declared(item, &Names::new());
                    return Ok(());
                }
                let row = self.layouts.rows(expected)?;
                let shape = self.layouts.row_shape(row).ok_or(REFUSED)?;
                let (shape, first) = match expected {
                    Kind::Map(..) => {
                        let (value, range) = shape.field(1);
                        (value.clone(), range.start)
                    }
                    _ => (shape, 0),
                };
                let mut inner = vec![];
                self.value(item, known, &shape, first, &[], None, &mut inner)?;
                debug_assert!(self.compared > before);
                parts.push(Part {
                    lane,
                    when: when.to_vec(),
                    test: Test::Items { row, parts: inner },
                });
                Ok(())
            }
            _ if declared(expected, &Names::new()) == 0 => Ok(()),
            _ => Err(REFUSED),
        }
    }

    fn fields<'k>(
        &mut self,
        fields: impl Iterator<Item = (&'k Kind, &'k Kind)>,
        shape: &Shape,
        lane: usize,
        when: &[(usize, usize)],
        path: Option<Vec<usize>>,
        parts: &mut Vec<Part>,
    ) -> Result<(), &'static str> {
        for (at, (expected, actual)) in fields.enumerate() {
            let (field, range) = shape.field(at);
            let path = path.clone().map(|mut path| {
                path.push(at);
                path
            });
            let lane = lane + range.start;
            self.value(expected, actual, field, lane, when, path, parts)?;
        }
        Ok(())
    }
}

/// Whether every extent that `expected` fixes is fixed alike in `actual`.
fn proves(expected: &Kind, actual: &Kind) -> bool {
    match (expected, actual) {
        (_, Kind::Bottom) => true,
        (Kind::Dense(_, expected), Kind::Dense(_, actual)) => {
            expected.len() == actual.len()
                && expected
                    .iter()
                    .zip(actual.iter())
                    .all(|(expected, actual)| expected.is_none() || expected == actual)
        }
        (Kind::Seq(a), Kind::Seq(b) | Kind::Dense(b, _))
        | (Kind::Map(_, a), Kind::Map(_, b))
        | (Kind::Option(a), Kind::Option(b)) => proves(a, b),
        (Kind::Result(a, b), Kind::Result(c, d)) => proves(a, c) && proves(b, d),
        (Kind::Tuple(a), Kind::Tuple(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| proves(a, b))
        }
        (Kind::Record(a), Kind::Record(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|((_, a), (_, b))| proves(a, b))
        }
        _ => declared(expected, &Names::new()) == 0,
    }
}

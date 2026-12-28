//! Extents that a declared type fixes. The interpreter compares each one with
//! the value in `check_value`. Here the lowering has to decide each of them:
//! the types prove it, a [`Check`] compares it at run time, or the build is
//! refused. [`settle`] counts them again without looking at the decisions, so
//! an extent that a decision forgets is an internal error, never a program
//! that ignores it.
use super::{
    super::{
        Kind, Plan, ScalarOp, TextOp, context, json::JsonOp, streams::StreamOp, sums::Sum,
        tables::TableOp,
    },
    aggregate::{Case, Shape},
    layouts::Layouts,
    matrices,
};
use crate::composite::scalars::patterns::SumCase;
use crate::modules::ChannelOp;
use crate::native_ssa::{HOLE, SiteId};
use std::borrow::Cow;
use std::collections::BTreeMap;

pub(super) const REFUSED: &str = "this fixed extent cannot be compared at run time yet";
pub(super) const UNCOMPARED: &str = "its type fixes a length that nothing compares (bn-138nh); pass the vector whose length is fixed through any(v) : Vec Int _ → Vec Int _ ← v, and the length is compared where a later type fixes it";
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
    /// An extent that has a lane of its own there.
    Word {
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
    /// Every extent of an array of rank two or more at once, as the
    /// interpreter compares them. `None` accepts any. The words follow the
    /// lane of the cells. The site has a hole for each actual extent, then for
    /// each named one.
    Shape(Vec<Option<Extent>>, Option<SiteId>),
    /// Every item of a collection in order. The lanes are those of its row.
    Items {
        row: usize,
        parts: Vec<Part>,
    },
}

impl Part {
    /// The lanes that the comparison reads besides the tags.
    pub(super) fn reads(&self) -> std::ops::Range<usize> {
        match &self.test {
            Test::Shape(extents, _) => self.lane + 1..self.lane + 1 + extents.len(),
            _ => self.lane..self.lane + 1,
        }
    }
}

/// The mismatch of a matrix, with a hole for each number that only the run
/// knows.
pub(super) fn shape_message(expected: &[Option<Extent>]) -> String {
    let extent = |extent: &Option<Extent>| match extent {
        None => "_".into(),
        Some(Extent::Fixed(extent)) => extent.to_string(),
        Some(_) => HOLE.to_string(),
    };
    format!(
        "shape {} does not match expected [{}]",
        matrices::holes(expected.len()),
        expected.iter().map(extent).collect::<Vec<_>>().join(", ")
    )
}

/// Give the comparisons of matrices their sites.
pub(super) fn add_sites<E>(
    parts: &mut [Part],
    add: &mut dyn FnMut(String) -> Result<SiteId, E>,
) -> Result<(), E> {
    for part in parts {
        match &mut part.test {
            Test::Length(_) => {}
            Test::Shape(extents, site) => *site = Some(add(shape_message(extents))?),
            Test::Items { parts, .. } => add_sites(parts, add)?,
        }
    }
    Ok(())
}

/// The comparisons of one value, in the order of the interpreter.
pub(super) struct Check {
    /// The slot whose lanes are compared, unless they are the entry's result.
    pub(super) slot: Option<usize>,
    /// Compares what a loop's step returns in `Stop`, not in `Continue`.
    pub(super) stop: bool,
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
    /// The record field that a failure names.
    pub(super) field: Option<&'a str>,
    /// Whether this is what a loop's step returns in `Stop`.
    pub(super) stop: bool,
}

impl Demand<'_> {
    /// Whether the type of the value leaves an extent to run time.
    pub(super) fn compares(&self) -> bool {
        !proves(&self.expected, self.actual)
    }
}

/// Every comparison that a step makes before or after its own work.
///
/// The operations that compare nothing return a value under the type it already
/// had: `spawn`, `join` and `scope` too, whose types come from the result of
/// their body, and `receive`, because `send` compares each message with the
/// type of the channel.
pub(super) fn demands(plan: &Plan, index: usize) -> Vec<Demand<'_>> {
    let step = &plan.steps[index];
    let result = &plan.slots[index + 1];
    let demand = |slot: usize, expected| Demand {
        slot,
        actual: &plan.slots[slot],
        expected,
        field: None,
        stop: false,
    };
    match &step.op {
        // The list of its rows compares their lengths itself.
        ScalarOp::ToSeq if matrices::is_matrix(&plan.slots[step.src]) => vec![],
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
                Demand {
                    field: Some(key),
                    ..demand(*slot, Cow::Borrowed(field))
                }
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
        ScalarOp::Channel(ChannelOp::Send, Some(message)) => match &plan.slots[step.src] {
            Kind::Sender(item) => vec![demand(*message, Cow::Borrowed(&**item))],
            _ => unreachable!("typed channel endpoint"),
        },
        ScalarOp::Repeat(repeat) => {
            let Some(state) = repeat.seed.map(|seed| &plan.slots[seed]) else {
                return vec![];
            };
            let returned = |actual, stop| Demand {
                slot: repeat.body.result,
                actual,
                expected: Cow::Borrowed(state),
                field: None,
                stop,
            };
            match &plan.slots[repeat.body.result] {
                Kind::Transition(next, last) if repeat.kind.takes_transition() => {
                    let mut found = vec![returned(next, false)];
                    // A Stop of another type has nothing to compare with.
                    if state.accepts(last) {
                        found.push(returned(last, true));
                    }
                    found
                }
                next => vec![returned(next, false)],
            }
        }
        ScalarOp::TryFold { seed, body, .. } => vec![Demand {
            slot: body.result,
            // The type of the step holds the type of the seed, so it proves
            // nothing about the state that the body returns.
            actual: match &plan.slots[body.result] {
                Kind::Result(next, _) => next,
                other => other,
            },
            expected: Cow::Borrowed(&plan.slots[*seed]),
            field: None,
            stop: false,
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
                field: None,
                stop: false,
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
        | ScalarOp::TaskPair(_)
        | ScalarOp::PairInput(_)
        | ScalarOp::Channel(..)
        | ScalarOp::WithFile { .. }
        | ScalarOp::ReadUpTo { .. }
        | ScalarOp::ArrayCall(..)
        | ScalarOp::ArrayStep(..)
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
        | ScalarOp::Shrinks(_)
        | ScalarOp::Transition { .. } => vec![],
    }
}

/// Whether the type of a step fixes an extent that neither the types of the
/// values it returns prove nor the step compares.
///
/// [`demands`] takes the types of the slots as proof, so every step has to be
/// honest: if the slots it reads are, its own slot is too. Where branches meet,
/// or where a tuple took its type from a sibling, that was not so (bn-138nh).
///
/// This is a safeguard. Type inference now keeps only lengths that every side
/// proves (bn-143g0), and no known program is refused here. A unit test puts
/// such a type back. If a program is refused, look for the step whose type
/// claims too much: the interpreter and stock builds trust that type too.
pub(super) fn overclaims(plan: &Plan, index: usize) -> bool {
    let step = &plan.steps[index];
    let result = &plan.slots[index + 1];
    let slot = |id: usize| &plan.slots[id];
    let returns = |id: usize| proves(result, slot(id));
    let honest = match &step.op {
        ScalarOp::Product(layout, _) => Kind::from_layout(layout, |&id| Some(slot(id).clone()))
            .is_some_and(|actual| proves(result, &actual)),
        // The items of a `Seq` are compared.
        ScalarOp::Collection(items) => match result {
            // Such a literal compares its extents itself.
            kind if matrices::is_matrix(kind) => true,
            Kind::Dense(..) => result
                .element()
                .is_some_and(|item| items.iter().all(|&id| proves(&item, slot(id)))),
            _ => true,
        },
        ScalarOp::Select { arms, .. } => arms.iter().all(|arm| returns(arm.result)),
        ScalarOp::Match(_) => context::branch_results(&step.op).into_iter().all(returns),
        // An error that returns early has the error type of the boundary.
        ScalarOp::Boundary(block) => returns(block.result),
        ScalarOp::Sum(op) => match (op, result, slot(step.src)) {
            (&Sum::GetOr(other), _, Kind::Option(value) | Kind::Result(value, _)) => {
                proves(result, value) && returns(other)
            }
            (Sum::Some, Kind::Option(value), actual)
            | (Sum::Ok, Kind::Result(value, _), actual)
            | (Sum::Err, Kind::Result(_, value), actual) => proves(value, actual),
            (Sum::Propagate | Sum::Must, _, Kind::Result(value, _))
            | (Sum::Must, _, Kind::Option(value)) => proves(result, value),
            (Sum::None | Sum::Discard, ..) => true,
            _ => false,
        },
        ScalarOp::Transition { stop: stops } => match result {
            Kind::Transition(state, stop) => {
                proves(if *stops { stop } else { state }, slot(step.src))
            }
            _ => false,
        },
        ScalarOp::Map { body, .. } => match result {
            Kind::Seq(item) => proves(item, slot(body.result)),
            _ => false,
        },
        ScalarOp::MapErr { mapper, .. } => match (result, slot(step.src)) {
            (Kind::Result(ok, error), Kind::Result(actual, _)) => {
                proves(ok, actual) && proves(error, slot(mapper.result))
            }
            _ => false,
        },
        // The interpreter compares what a literal of lists holds, but a build
        // that takes the parts from their own slots has no such literal.
        ScalarOp::Text(TextOp::ConcatSeq, _) => match (result, slot(step.src)) {
            (Kind::Seq(item), Kind::Seq(parts) | Kind::Dense(parts, _)) => {
                parts.element().is_some_and(|part| proves(item, &part))
            }
            _ => true,
        },
        // These make numbers and text. A key of a map entry fixes no extent,
        // because no dense value is hashable, and `demands` lists the value.
        ScalarOp::Text(TextOp::Json(JsonOp::Look | JsonOp::Token | JsonOp::Quote), _)
        | ScalarOp::Text(TextOp::JoinLiteral | TextOp::DecodeLossy | TextOp::FromRunes, _) => true,
        // The call compares what comes back (`recursive_calls.rs`).
        ScalarOp::Recurse(..) => true,
        // `demands` lists what these return.
        ScalarOp::Ascribe(..)
        | ScalarOp::ToSeq
        | ScalarOp::Construct(..)
        | ScalarOp::RecordUpdate(_)
        | ScalarOp::TryFold { .. }
        | ScalarOp::Repeat(_)
        | ScalarOp::Stream(_)
        | ScalarOp::Channel(..)
        // These return their operand, a part of it, or a type of their own.
        // `stack` compares what its own type declares.
        | ScalarOp::Argument(_)
        | ScalarOp::Constant(..)
        | ScalarOp::Field(_)
        | ScalarOp::MatchProject(_)
        | ScalarOp::Unary(_)
        | ScalarOp::Binary(..)
        | ScalarOp::Elementwise(..)
        | ScalarOp::Text(..)
        | ScalarOp::Interpolate(_)
        | ScalarOp::Host(..)
        | ScalarOp::Task(..)
        | ScalarOp::TaskGroup(_)
        | ScalarOp::TaskPair(_)
        | ScalarOp::PairInput(_)
        | ScalarOp::WithFile { .. }
        | ScalarOp::ReadUpTo { .. }
        | ScalarOp::ArrayCall(..)
        | ScalarOp::ArrayStep(..)
        | ScalarOp::Near { .. }
        | ScalarOp::ExpectFailure { .. }
        | ScalarOp::Contract { .. }
        | ScalarOp::MapErrInput
        | ScalarOp::ParSum
        | ScalarOp::MapItem
        | ScalarOp::FoldItem
        | ScalarOp::FoldState
        | ScalarOp::Logical { .. }
        | ScalarOp::Chain(_)
        | ScalarOp::LoopInput { .. }
        | ScalarOp::Shrinks(_) => true,
    };
    !honest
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
            Kind::Seq(item) | Kind::Map(_, item) | Kind::Option(item) => fixed(item),
            Kind::Result(ok, error) | Kind::Transition(ok, error) => fixed(ok) + fixed(error),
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
        let inside = |shape: &Shape, case: Case| {
            let (tag, payload, range) = shape.alternative(&case);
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
                let matrix = axes.len() > 1;
                if matrix && known.is_none() {
                    return Err(REFUSED);
                }
                let mut compared = vec![];
                let before = self.compared;
                for (axis, &extent) in axes.iter().enumerate() {
                    let named = path
                        .as_ref()
                        .and_then(|path| self.names.get(&(path.clone(), axis)));
                    let extent = match (extent, named) {
                        (Some(extent), _) if known.is_some_and(|k| k[axis] == Some(extent)) => {
                            self.proved += 1;
                            compared.push(Some(Extent::Fixed(extent as i64)));
                            continue;
                        }
                        (Some(extent), _) => {
                            Extent::Fixed(i64::try_from(extent).map_err(|_| REFUSED)?)
                        }
                        (None, Some(&extent)) => extent,
                        (None, None) => {
                            compared.push(None);
                            continue;
                        }
                    };
                    self.compared += 1;
                    if matrix {
                        compared.push(Some(extent));
                        continue;
                    }
                    parts.push(Part {
                        lane,
                        when: when.to_vec(),
                        test: Test::Length(extent),
                    });
                }
                if matrix && self.compared > before {
                    parts.push(Part {
                        lane,
                        when: when.to_vec(),
                        test: Test::Shape(compared, None),
                    });
                }
                Ok(())
            }
            (Kind::Option(expected), Kind::Option(actual)) => {
                let (shape, lane, when) = inside(shape, Case::Sum(SumCase::Some));
                self.value(expected, actual, &shape, lane, &when, None, parts)
            }
            (Kind::Result(ok, error), Kind::Result(known_ok, known_error)) => {
                for (expected, actual, case) in [
                    (ok, known_ok, SumCase::Ok),
                    (error, known_error, SumCase::Err),
                ] {
                    let (shape, lane, when) = inside(shape, Case::Sum(case));
                    self.value(expected, actual, &shape, lane, &when, None, parts)?;
                }
                Ok(())
            }
            (Kind::Transition(state, stop), Kind::Transition(known_state, known_stop)) => {
                for (expected, actual, case) in [
                    (state, known_state, Case::Continue),
                    (stop, known_stop, Case::Stop),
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
            (Kind::Seq(item), Kind::Seq(_) | Kind::Dense(..))
            | (Kind::Map(_, item), Kind::Map(..)) => {
                let known = match actual {
                    Kind::Seq(known) | Kind::Map(_, known) => known.as_ref(),
                    _ => &actual.element().ok_or(REFUSED)?,
                };
                let before = self.compared;
                if declared(item, &Names::new()) == 0 {
                    return Ok(());
                }
                // Without a comparison the row may lack a layout.
                if proves(item, known) {
                    self.proved += declared(item, &Names::new());
                    return Ok(());
                }
                // The rows of a matrix are not stored apart (bn-3qtj5).
                if matrices::is_matrix(actual) {
                    return Err(REFUSED);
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
pub(super) fn proves(expected: &Kind, actual: &Kind) -> bool {
    match (expected, actual) {
        (_, Kind::Bottom) => true,
        (Kind::Dense(_, expected), Kind::Dense(_, actual)) => {
            expected.len() == actual.len()
                && expected
                    .iter()
                    .zip(actual.iter())
                    .all(|(expected, actual)| expected.is_none() || expected == actual)
        }
        (Kind::Seq(a), Kind::Dense(..)) => actual.element().is_some_and(|item| proves(a, &item)),
        (Kind::Seq(a), Kind::Seq(b))
        | (Kind::Map(_, a), Kind::Map(_, b))
        | (Kind::Option(a), Kind::Option(b)) => proves(a, b),
        (Kind::Result(a, b), Kind::Result(c, d))
        | (Kind::Transition(a, b), Kind::Transition(c, d)) => proves(a, c) && proves(b, d),
        (Kind::Tuple(a), Kind::Tuple(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| proves(a, b))
        }
        (Kind::Record(a), Kind::Record(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|((_, a), (_, b))| proves(a, b))
        }
        _ => declared(expected, &Names::new()) == 0,
    }
}

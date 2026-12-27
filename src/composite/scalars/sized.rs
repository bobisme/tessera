//! Where an Int takes the sized type of the values beside it, I64 or U8
//! (bn-3jfeo).
//!
//! Both operands of an operation have one type. An Int becomes an I64 or a U8
//! only if its bounds are known before the program runs and fit that type: a
//! literal, a length, a type such as `Int[0..9]`, or `+`, `-` and `×` of those.
//! Anything else needs `toI64`, `toU8` or `toInt`. Values have the same form at run time, so nothing below
//! the type check notices a mistake made here.
use super::{
    Binary, Kind, Plan, Scalar, ScalarOp, Step, Sum, TaskOp, TextOp, TypeNames, Unary, context,
    exact, mutate,
    patterns::{Projection, SumCase},
    repetition::Repetition,
    symbolic,
    tables::TableOp,
};
use crate::{modules::ChannelOp, products::Layout};
use std::{collections::BTreeMap, sync::Arc};

#[cfg(test)]
#[path = "sized_tests.rs"]
mod tests;

/// The type of a value that `loopDecreasing` starts from, without the bounds of an
/// Int. A step such as `n - 1` has none either.
pub(crate) const START: &str = "the start of a loop";

/// How many steps to visit when looking for the bounds of one value.
const VISITS: usize = 256;

/// The type `actual` with the sized type at each place where it has an Int and
/// `wanted` has a sized type, if there is one.
fn merged(actual: &Kind, wanted: &Kind) -> Option<Kind> {
    aligned(actual, wanted, true)
}

/// The type `actual` with Int where it has a sized type and `wanted` has an Int. The
/// value a loop starts from keeps its Ints, whatever its state becomes.
pub(super) fn lowered(actual: &Kind, wanted: &Kind) -> Option<Kind> {
    aligned(actual, wanted, false)
}

fn aligned(actual: &Kind, wanted: &Kind, up: bool) -> Option<Kind> {
    let merged = |a: &Kind, b: &Kind| aligned(a, b, up);
    let pair = |a: &Kind, b: &Kind, x: &Kind, y: &Kind| match (merged(a, x), merged(b, y)) {
        (None, None) => None,
        (first, second) => Some((
            first.unwrap_or_else(|| a.clone()).into(),
            second.unwrap_or_else(|| b.clone()).into(),
        )),
    };
    match (actual, wanted) {
        (Kind::Int(_), sized) if up && sized.sized() => Some(sized.clone()),
        (sized, Kind::Int(_)) if !up && sized.sized() => Some(Kind::INT),
        (Kind::Dense(cell, dims), Kind::Dense(other, _)) => {
            merged(cell, other).map(|cell| Kind::Dense(cell.into(), dims.clone()))
        }
        (Kind::Dense(_, dims), Kind::Seq(item)) => {
            let row = merged(&actual.element()?, item)?;
            let cell = match row {
                Kind::Dense(cell, _) => cell,
                cell => cell.into(),
            };
            Some(Kind::Dense(cell, dims.clone()))
        }
        (Kind::Seq(item), Kind::Dense(..)) => Some(Kind::seq(merged(item, &wanted.element()?)?)),
        (Kind::Seq(a), Kind::Seq(b)) => Some(Kind::seq(merged(a, b)?)),
        (Kind::Set(a), Kind::Set(b)) => Some(Kind::Set(merged(a, b)?.into())),
        (Kind::Option(a), Kind::Option(b)) => Some(Kind::Option(merged(a, b)?.into())),
        (Kind::Map(a, b), Kind::Map(x, y)) => pair(a, b, x, y).map(|(a, b)| Kind::Map(a, b)),
        (Kind::Result(a, b), Kind::Result(x, y)) => {
            pair(a, b, x, y).map(|(a, b)| Kind::Result(a, b))
        }
        (Kind::Transition(a, b), Kind::Transition(x, y)) => {
            pair(a, b, x, y).map(|(a, b)| Kind::Transition(a, b))
        }
        (Kind::Tuple(a), Kind::Tuple(b)) if a.len() == b.len() => {
            Some(Kind::Tuple(all_aligned(a.iter().zip(b.iter()), up)?.into()))
        }
        (Kind::Applied(head, a), Kind::Applied(other, b)) if head == other => Some(Kind::Applied(
            head.clone(),
            all_aligned(a.iter().zip(b.iter()), up)?.into(),
        )),
        (Kind::Record(a), Kind::Record(b))
            if a.iter()
                .map(|(name, _)| name)
                .eq(b.iter().map(|(name, _)| name)) =>
        {
            let kinds = all_aligned(a.iter().map(|(_, a)| a).zip(b.iter().map(|(_, b)| b)), up)?;
            let names = a.iter().map(|(name, _)| name.clone());
            Some(Kind::Record(names.zip(kinds).collect()))
        }
        _ => None,
    }
}

/// The type that a step saw at an operand of type `actual`, given its result.
pub(super) fn seen(actual: &Kind, result: &Kind) -> Kind {
    merged(actual, result).unwrap_or_else(|| actual.clone())
}

/// Whether a type in a signature has an Int without bounds.
pub(super) fn names_int(ty: &str) -> bool {
    crate::source::scan(ty).tokens.iter().any(|token| {
        &ty[token.span.clone()] == "Int" && !ty[token.span.end..].starts_with(['[', ':'])
    })
}

/// The same type or signature with I64 for each Int without bounds.
pub(super) fn with_i64(ty: &str) -> String {
    let mut text = String::new();
    let mut from = 0;
    for token in crate::source::scan(ty).tokens {
        let bounded = ty[token.span.end..].starts_with('[');
        if &ty[token.span.clone()] == "Int" && !bounded {
            text += &ty[from..token.span.start];
            text += "I64";
            from = token.span.end;
        }
    }
    text + &ty[from..]
}

impl Kind {
    /// The type with an Int for each sized integer: what native code stores.
    pub(super) fn plain(&self) -> Kind {
        let part = |kind: &Arc<Kind>| Arc::new(kind.plain());
        match self {
            Self::I64 => Self::INT,
            Self::U8 => Self::Int(self.interval()),
            Self::Seq(item) => Self::Seq(part(item)),
            Self::Set(item) => Self::Set(part(item)),
            Self::Option(item) => Self::Option(part(item)),
            Self::Secret(item) => Self::Secret(part(item)),
            Self::Dense(cell, dims) => Self::Dense(part(cell), dims.clone()),
            Self::Map(key, item) => Self::Map(part(key), part(item)),
            Self::Result(ok, error) => Self::Result(part(ok), part(error)),
            Self::Transition(next, stop) => Self::Transition(part(next), part(stop)),
            Self::Stream(item, error) => Self::Stream(part(item), part(error)),
            Self::Task(item) => Self::Task(part(item)),
            Self::Sender(item) => Self::Sender(part(item)),
            Self::Receiver(item) => Self::Receiver(part(item)),
            Self::Tuple(items) => Self::Tuple(items.iter().map(Self::plain).collect()),
            Self::Applied(head, items) => {
                Self::Applied(head.clone(), items.iter().map(Self::plain).collect())
            }
            Self::Record(fields) => {
                let fields = fields.iter();
                Self::Record(
                    fields
                        .map(|(name, kind)| (name.clone(), kind.plain()))
                        .collect(),
                )
            }
            kind => kind.clone(),
        }
    }
}

fn all_aligned<'a>(
    pairs: impl Iterator<Item = (&'a Kind, &'a Kind)> + Clone,
    up: bool,
) -> Option<Vec<Kind>> {
    let found: Vec<_> = pairs.clone().map(|(a, b)| aligned(a, b, up)).collect();
    found.iter().any(Option::is_some).then(|| {
        let kept = pairs.map(|(a, _)| a);
        found
            .into_iter()
            .zip(kept)
            .map(|(found, kept)| found.unwrap_or_else(|| kept.clone()))
            .collect()
    })
}

/// What values that meet must become: the sized type where one of them has one. Parts that
/// one of them leaves open, as in `None()`, come from the others.
fn united(a: &Kind, b: &Kind) -> Kind {
    let both = |a: &Kind, b: &Kind| united(a, b);
    match (a, b) {
        (Kind::Bottom, kind) | (kind, Kind::Bottom) => kind.clone(),
        (Kind::Int(_), sized) | (sized, Kind::Int(_)) if sized.sized() => sized.clone(),
        (Kind::Seq(a), Kind::Seq(b)) => Kind::seq(both(a, b)),
        (Kind::Set(a), Kind::Set(b)) => Kind::Set(both(a, b).into()),
        (Kind::Option(a), Kind::Option(b)) => Kind::Option(both(a, b).into()),
        (Kind::Map(a, b), Kind::Map(x, y)) => Kind::Map(both(a, x).into(), both(b, y).into()),
        (Kind::Result(a, b), Kind::Result(x, y)) => Kind::result(both(a, x), both(b, y)),
        (Kind::Transition(a, b), Kind::Transition(x, y)) => {
            Kind::Transition(both(a, x).into(), both(b, y).into())
        }
        (Kind::Tuple(a), Kind::Tuple(b)) if a.len() == b.len() => {
            Kind::Tuple(a.iter().zip(b.iter()).map(|(a, b)| both(a, b)).collect())
        }
        (Kind::Applied(head, a), Kind::Applied(other, b)) if head == other => Kind::Applied(
            head.clone(),
            a.iter().zip(b.iter()).map(|(a, b)| both(a, b)).collect(),
        ),
        (Kind::Record(a), Kind::Record(b))
            if a.iter()
                .map(|(name, _)| name)
                .eq(b.iter().map(|(name, _)| name)) =>
        {
            let fields = a.iter().zip(b.iter());
            Kind::Record(
                fields
                    .map(|((name, a), (_, b))| (name.clone(), both(a, b)))
                    .collect(),
            )
        }
        _ => merged(a, b).unwrap_or_else(|| a.clone()),
    }
}

/// `kind` as an operand of elementwise arithmetic beside `other`.
fn beside(kind: &Kind, other: &Kind) -> Kind {
    let sized = other.cell();
    if !sized.sized() {
        return kind.clone();
    }
    match kind {
        Kind::Int(_) => sized.clone(),
        Kind::Seq(item) if item.integer() => Kind::seq(sized.clone()),
        Kind::Dense(cell, dims) if cell.integer() => {
            Kind::Dense(sized.clone().into(), dims.clone())
        }
        kind => kind.clone(),
    }
}

/// The type of a state after `Stop`, which may differ from that in `Continue`.
fn next_state(repeat: Repetition, state: &Kind, body: &Kind) -> Kind {
    match body {
        Kind::Transition(..) if repeat == Repetition::FoldWhile => Kind::transition(state.clone()),
        Kind::Transition(..) => Kind::Transition(state.clone().into(), Kind::Bottom.into()),
        _ => state.clone(),
    }
}

/// The operands whose view a step changed, with the types they really have.
pub(super) type Undo = Vec<(usize, Kind)>;

/// The place of a value inside the one that a step reads it from.
#[derive(Clone, Copy)]
pub(super) enum Part {
    Field(usize),
    Some,
    Ok,
    Err,
    Item,
}

impl Part {
    /// `whole` with a part of type `new` at this place.
    fn placed(self, whole: &Kind, new: Kind) -> Option<Kind> {
        Some(match (self, whole) {
            (Self::Field(n), Kind::Tuple(items)) => {
                let mut items = items.to_vec();
                *items.get_mut(n)? = new;
                Kind::Tuple(items.into())
            }
            (Self::Field(n), Kind::Record(fields)) => {
                let mut fields = fields.to_vec();
                fields.get_mut(n)?.1 = new;
                Kind::Record(fields.into())
            }
            (Self::Some, Kind::Option(_)) => Kind::Option(new.into()),
            (Self::Ok, Kind::Result(_, error)) => Kind::Result(new.into(), error.clone()),
            (Self::Err, Kind::Result(ok, _)) => Kind::Result(ok.clone(), new.into()),
            (Self::Item, Kind::Seq(_) | Kind::Dense(..)) => {
                // `merged` keeps the lengths of an array.
                merged(whole, &Kind::seq(new))?
            }
            _ => return None,
        })
    }
}

#[derive(Default)]
pub(super) struct Sized {
    /// Steps whose value has a sized type where it would have an Int, mostly those
    /// that read the state of a loop. Checking a loop again keeps what is known
    /// about it: nested loops would take exponential time otherwise.
    states: BTreeMap<usize, Kind>,
    /// The first problem of a loop before its state changed, by the same step.
    first: BTreeMap<usize, (usize, String)>,
}

/// What this module reads about a program, besides the types.
#[derive(Clone, Copy)]
pub(super) struct Program<'a> {
    pub steps: &'a [Step],
    pub readers: &'a [usize],
    pub hints: &'a [Option<Kind>],
    pub names: &'a TypeNames,
    pub calls: &'a symbolic::Calls,
}

impl Program<'_> {
    /// The steps before `end` that check the arguments of the same call.
    fn arguments(&self, boundary: &symbolic::Boundary, end: usize) -> Vec<usize> {
        let mut found = vec![];
        for (at, step) in self.steps[..end].iter().enumerate().rev() {
            if let ScalarOp::Ascribe(_, Some(other)) = &step.op
                && other.call() == boundary.call()
                && let Some((_, Some(argument))) = other.either()
            {
                found.push(at);
                if argument == 0 {
                    break;
                }
            }
        }
        found.reverse();
        found
    }

    fn step(&self, id: usize) -> Option<&Step> {
        self.steps.get(id.checked_sub(1)?)
    }

    /// Bounds of an Int that hold in every run.
    fn bounds(&self, id: usize, slots: &[Kind], visits: &mut usize) -> Option<(i64, i64)> {
        *visits = visits.checked_sub(1)?;
        let Kind::Int(declared) = slots[id] else {
            return None;
        };
        if declared.is_some() {
            return declared;
        }
        let step = self.step(id)?;
        let mut any = |ids: &[usize]| {
            ids.iter()
                .map(|&id| self.bounds(id, slots, visits))
                .reduce(|a, b| {
                    let ((a, b), (c, d)) = (a?, b?);
                    Some((a.min(c), b.max(d)))
                })
                .flatten()
        };
        match &step.op {
            ScalarOp::Constant(Scalar::Int(value), _) => {
                value.word_or_error().ok().map(|value| (value, value))
            }
            ScalarOp::Text(TextOp::Length, _) => Some(exact::LENGTH),
            // A declared Int may have any value, whatever this call passes.
            ScalarOp::Ascribe(_, Some(boundary)) if !boundary.declares_int() => any(&[step.src]),
            ScalarOp::Boundary(block) => any(&[block.result]),
            ScalarOp::Unary(Unary::Neg) => {
                let (low, high) = any(&[step.src])?;
                Some((high.checked_neg()?, low.checked_neg()?))
            }
            ScalarOp::Select { .. } | ScalarOp::Match(_) => any(&context::branch_results(&step.op)),
            ScalarOp::Binary(op, rhs) => {
                let (a, b) = (any(&[step.src])?, any(&[*rhs])?);
                if *op == Binary::Quotient {
                    // No divisor makes a whole number larger.
                    let most = a.0.checked_abs()?.max(a.1.checked_abs()?);
                    return Some((-most, most));
                }
                exact::arithmetic(*op, a, b)
            }
            _ => {
                let (src, part) = self.projection(id, slots)?;
                any(&self.built(src, part, slots)?)
            }
        }
    }

    /// The value that the one at `id` is a part of.
    pub(super) fn projection(&self, id: usize, slots: &[Kind]) -> Option<(usize, Part)> {
        let step = self.step(id)?;
        let part = match &step.op {
            ScalarOp::Field(name) | ScalarOp::MatchProject(Projection::Field(name)) => {
                Part::Field(slots[step.src].field(name)?.0)
            }
            ScalarOp::MatchProject(Projection::SumPayload(case)) => match case {
                SumCase::Some => Part::Some,
                SumCase::Ok => Part::Ok,
                SumCase::Err => Part::Err,
                SumCase::None => return None,
            },
            ScalarOp::Sum(Sum::Propagate) => Part::Ok,
            ScalarOp::Sum(Sum::Must) => match &slots[step.src] {
                Kind::Option(_) => Part::Some,
                _ => Part::Ok,
            },
            ScalarOp::MapErrInput => Part::Err,
            ScalarOp::Text(TextOp::Index, _)
            | ScalarOp::MapItem
            | ScalarOp::FoldItem
            | ScalarOp::LoopInput { item: true } => Part::Item,
            _ => return None,
        };
        Some((step.src, part))
    }

    /// Every value that can be at this place of one that is built in place.
    pub(super) fn built(&self, id: usize, part: Part, slots: &[Kind]) -> Option<Vec<usize>> {
        let step = self.step(id)?;
        let each = |ids: Vec<usize>| {
            let found = ids.into_iter().map(|id| self.built(id, part, slots));
            Some(found.collect::<Option<Vec<_>>>()?.concat())
        };
        let leaf = |layout: &Layout<usize>| match layout {
            Layout::Leaf(id) => Some(vec![*id]),
            _ => None,
        };
        match (&step.op, part) {
            (ScalarOp::Collection(items), Part::Item) => Some(items.to_vec()),
            (ScalarOp::Map { body, .. }, Part::Item) => Some(vec![body.result]),
            (
                ScalarOp::Text(
                    TextOp::Slice
                    | TextOp::Filter
                    | TextOp::Sort
                    | TextOp::SortBy
                    | TextOp::Reverse
                    | TextOp::Distinct,
                    _,
                ),
                Part::Item,
            ) => self.built(step.src, part, slots),
            (ScalarOp::Product(Layout::Tuple(items), _), Part::Field(n)) => leaf(items.get(n)?),
            (ScalarOp::Product(Layout::Record(fields), _), Part::Field(n)) => {
                leaf(&fields.get(n)?.1)
            }
            (ScalarOp::Sum(Sum::Some), Part::Some)
            | (ScalarOp::Sum(Sum::Ok), Part::Ok)
            | (ScalarOp::Sum(Sum::Err), Part::Err) => Some(vec![step.src]),
            (ScalarOp::Sum(Sum::None), Part::Some)
            | (ScalarOp::Sum(Sum::Ok), Part::Err)
            | (ScalarOp::Sum(Sum::Err), Part::Ok) => Some(vec![]),
            (ScalarOp::Boundary(block), _) => self.built(block.result, part, slots),
            (ScalarOp::Ascribe(_, Some(boundary)), _) if !boundary.declares_int() => {
                self.built(step.src, part, slots)
            }
            (ScalarOp::Select { .. } | ScalarOp::Match(_), _) => {
                each(context::branch_results(&step.op))
            }
            _ => {
                let (src, outer) = self.projection(id, slots)?;
                each(self.built(src, outer, slots)?)
            }
        }
    }

    /// Give a value that the program returns its declared type.
    pub(super) fn returned(&self, id: usize, wanted: &Kind, slots: &mut [Kind]) {
        if self.fits(id, wanted, slots) {
            self.change(id, wanted, false, slots, &mut vec![]);
        }
    }

    /// The same for a value inside a body whose type is stated there. The parts
    /// that it is built from keep their types.
    pub(super) fn declared(&self, id: usize, wanted: &Kind, slots: &mut [Kind]) {
        if self.fits(id, wanted, slots) {
            let mut undo = vec![];
            self.change(id, wanted, false, slots, &mut undo);
            for (part, kind) in undo.into_iter().filter(|(part, _)| *part != id) {
                slots[part] = kind;
            }
        }
    }

    pub(super) fn known(&self, id: usize, slots: &[Kind]) -> Option<(i64, i64)> {
        self.bounds(id, slots, &mut VISITS.clone())
    }

    /// The parts of a value built in place, with what each must become.
    fn parts(&self, id: usize, wanted: &Kind) -> Option<Vec<(usize, Kind)>> {
        let step = self.step(id)?;
        Some(match (&step.op, wanted) {
            (ScalarOp::Collection(items), Kind::Seq(_) | Kind::Dense(..)) => {
                let item = wanted.element()?;
                items.iter().map(|&id| (id, item.clone())).collect()
            }
            (ScalarOp::Product(layout, _), _) => context::product_parts(layout, wanted)?
                .into_iter()
                .map(|(id, kind)| (id, kind.clone()))
                .collect(),
            (ScalarOp::Sum(Sum::Some), Kind::Option(item))
            | (ScalarOp::Sum(Sum::Ok), Kind::Result(item, _))
            | (ScalarOp::Sum(Sum::Err), Kind::Result(_, item))
            | (ScalarOp::Transition { stop: false }, Kind::Transition(item, _))
            | (ScalarOp::Transition { stop: true }, Kind::Transition(_, item)) => {
                vec![(step.src, item.as_ref().clone())]
            }
            (ScalarOp::Select { .. } | ScalarOp::Match(_), _) => context::branch_results(&step.op)
                .into_iter()
                .map(|id| (id, wanted.clone()))
                .collect(),
            (ScalarOp::Boundary(block), _) => vec![(block.result, wanted.clone())],
            (ScalarOp::Ascribe(_, Some(boundary)), _) if !boundary.declares_int() => {
                vec![(step.src, wanted.clone())]
            }
            (
                ScalarOp::Text(
                    TextOp::Table(op @ (TableOp::MapFromEntries | TableOp::SetFromItems)),
                    _,
                ),
                _,
            ) => vec![(step.src, op.input_hint(Some(wanted))?)],
            _ => return None,
        })
    }

    /// Whether an Int has known bounds that all fit the type `sized`.
    fn within(&self, id: usize, sized: &Kind, slots: &[Kind]) -> bool {
        let (min, max) = sized.interval().unwrap_or((i64::MIN, i64::MAX));
        self.bounds(id, slots, &mut VISITS.clone())
            .is_some_and(|(low, high)| min <= low && high <= max)
    }

    /// Whether the value can have a sized type wherever `wanted` has it.
    fn fits(&self, id: usize, wanted: &Kind, slots: &[Kind]) -> bool {
        if merged(&slots[id], wanted).is_none() {
            return true;
        }
        if slots[id].integer() {
            return self.within(id, wanted, slots);
        }
        self.parts(id, wanted)
            .is_some_and(|parts| parts.iter().all(|(id, kind)| self.fits(*id, kind, slots)))
    }

    /// Change what the current step sees at `id`. A value that is also read
    /// elsewhere, or `shared` as part of one, gets its own type back afterwards.
    fn change(&self, id: usize, wanted: &Kind, shared: bool, slots: &mut [Kind], undo: &mut Undo) {
        let Some(kind) = merged(&slots[id], wanted) else {
            return;
        };
        let shared = shared || self.readers[id] != 1;
        let mut keep = shared;
        if slots[id].integer() {
            let literal = |step: &Step| matches!(step.op, ScalarOp::Constant(..));
            keep |= !self.step(id).is_some_and(literal);
        } else {
            for (id, kind) in self.parts(id, wanted).into_iter().flatten() {
                self.change(id, &kind, shared, slots, undo);
            }
        }
        if keep {
            undo.push((id, slots[id].clone()));
        }
        slots[id] = kind;
    }

    /// The type that a step needs its operands to have, as far as the others
    /// or the surroundings say.
    fn wanted(&self, index: usize, slots: &[Kind]) -> Vec<(usize, Kind)> {
        let step = &self.steps[index];
        let src = step.src;
        let hint = self.hints[index + 1].as_ref();
        let meet = |ids: &[usize], hint: Option<&Kind>| {
            let start = hint.cloned().unwrap_or(Kind::Bottom);
            let kind = ids
                .iter()
                .fold(start, |kind, &id| united(&kind, &slots[id]));
            ids.iter().map(|&id| (id, kind.clone())).collect::<Vec<_>>()
        };
        match &step.op {
            ScalarOp::Binary(op, rhs) | ScalarOp::Elementwise(op, rhs) => match op {
                Binary::Equal | Binary::Unequal => meet(&[src, *rhs], None),
                _ if matches!(slots[src], Kind::Tuple(_)) => meet(&[src, *rhs], None),
                _ => vec![
                    (src, beside(&slots[src], &slots[*rhs])),
                    (*rhs, beside(&slots[*rhs], &slots[src])),
                ],
            },
            ScalarOp::Select { .. } | ScalarOp::Match(_) => {
                meet(&context::branch_results(&step.op), hint)
            }
            ScalarOp::Collection(items) => {
                let item = hint.and_then(Kind::element);
                meet(items, item.as_ref())
            }
            ScalarOp::Product(layout, _) => hint
                .and_then(|hint| context::product_parts(layout, hint))
                .into_iter()
                .flatten()
                .map(|(id, kind)| (id, kind.clone()))
                .collect(),
            // The other arguments follow and already have their types.
            ScalarOp::Ascribe(_, Some(boundary)) if boundary.either().is_some() => {
                let others = self.steps[index + 1..]
                    .iter()
                    .map_while(|step| match &step.op {
                        ScalarOp::Ascribe(_, Some(other)) if other.call() == boundary.call() => {
                            let argument = matches!(other.either(), Some((_, Some(_))));
                            argument.then_some(slots.get(step.src)?)
                        }
                        _ => None,
                    });
                let known = self.calls.wanted(boundary);
                let sized = others.fold(known, |known, other| match other.cell() {
                    Kind::I64 => united(&known, &beside(&slots[src], other)),
                    _ => known,
                });
                vec![(src, sized)]
            }
            ScalarOp::Ascribe(_, Some(boundary)) => vec![(src, self.calls.wanted(boundary))],
            ScalarOp::Ascribe(ty, None) => Kind::parse_at(ty, self.names)
                .map(|kind| (src, kind))
                .into_iter()
                .collect(),
            ScalarOp::Construct(ctor, args) => hint
                .and_then(|hint| ctor.payload_kinds(hint, self.names).ok())
                .into_iter()
                .flat_map(|payload| args.iter().copied().zip(payload))
                .collect(),
            ScalarOp::RecordUpdate(updates) => {
                let mut record = slots[src].clone();
                let mut wanted = vec![];
                for (label, id) in updates {
                    if let Some((n, field)) = slots[src].field(label) {
                        wanted.push((*id, field.clone()));
                        let field = united(field, &slots[*id]);
                        record = Part::Field(n).placed(&record, field).unwrap_or(record);
                    }
                }
                wanted.push((src, record));
                wanted
            }
            ScalarOp::Sum(Sum::GetOr(id)) => match &slots[src] {
                Kind::Option(item) => {
                    let whole = Kind::Option(slots[*id].clone().into());
                    vec![(*id, item.as_ref().clone()), (src, whole)]
                }
                Kind::Result(item, error) => {
                    let whole = Kind::Result(slots[*id].clone().into(), error.clone());
                    vec![(*id, item.as_ref().clone()), (src, whole)]
                }
                _ => vec![],
            },
            ScalarOp::Sum(Sum::Some | Sum::Ok | Sum::Err) | ScalarOp::Transition { .. } => hint
                .and_then(|hint| self.parts(index + 1, hint))
                .unwrap_or_default(),
            ScalarOp::Text(TextOp::Table(op), args) => {
                let (key, item) = match &slots[src] {
                    Kind::Map(key, item) => (key, Some(item)),
                    Kind::Set(key) => (key, None),
                    _ => return vec![],
                };
                let item = item.map(|item| match op {
                    TableOp::StoreOptionalEntry => Kind::Option(item.clone()),
                    _ => item.as_ref().clone(),
                });
                let kinds = [Some(key.as_ref().clone()), item];
                let mut wanted: Vec<_> = args
                    .iter()
                    .zip(kinds)
                    .filter_map(|(id, kind)| Some(((*id)?, kind?)))
                    .collect();
                // An Int in the table itself can give way too.
                let kind = |at: usize| args[at].map(|id| &slots[id]);
                let key = kind(0).map_or(key.as_ref().clone(), |new| united(key, new));
                let table = match (&slots[src], op) {
                    (Kind::Map(_, item), TableOp::MapInsert) => {
                        let item = kind(1).map_or(item.as_ref().clone(), |new| united(item, new));
                        Kind::Map(key.into(), item.into())
                    }
                    (Kind::Map(_, item), _) => Kind::Map(key.into(), item.clone()),
                    _ => Kind::Set(key.into()),
                };
                wanted.push((src, table));
                wanted
            }
            ScalarOp::Text(TextOp::ConcatSeq, [Some(other), _]) => {
                let item = |kind: &Kind| kind.element().map(Kind::seq);
                match (item(&slots[src]), item(&slots[*other])) {
                    (Some(a), Some(b)) => {
                        let both = united(&a, &b);
                        vec![(src, both.clone()), (*other, both)]
                    }
                    _ => vec![],
                }
            }
            ScalarOp::Text(TextOp::IntAnd | TextOp::EqualEach, [Some(other), _]) => vec![
                (src, beside(&slots[src], &slots[*other])),
                (*other, beside(&slots[*other], &slots[src])),
            ],
            ScalarOp::Channel(ChannelOp::Send, Some(message)) => match &slots[src] {
                Kind::Sender(item) => vec![(*message, item.as_ref().clone())],
                _ => vec![],
            },
            ScalarOp::Recurse(callee, args)
                if callee.either.is_some() && args.iter().any(|&id| slots[id] == Kind::I64) =>
            {
                args.iter()
                    .map(|&id| (id, beside(&slots[id], &Kind::I64)))
                    .collect()
            }
            // A literal beside an array of I64.
            ScalarOp::ArrayStep(_, args)
                if args.iter().any(|&id| *slots[id].cell() == Kind::I64) =>
            {
                (args.iter())
                    .map(|&id| (id, beside(&slots[id], &Kind::I64)))
                    .collect()
            }
            ScalarOp::ArrayCall(call, args) if call.sized() => args
                .iter()
                .map(|&id| (id, beside(&slots[id], &Kind::I64)))
                .collect(),
            ScalarOp::Repeat(repeat) => {
                let (Some(seed), Some(state)) = (repeat.seed, repeat.state) else {
                    return vec![];
                };
                let (at, state, body) = (state, &slots[state], &slots[repeat.body.result]);
                let next = match body {
                    Kind::Transition(next, _) => next,
                    body => body,
                };
                vec![
                    (seed, state.clone()),
                    (repeat.body.result, next_state(repeat.kind, state, body)),
                    (at, next.clone()),
                ]
            }
            ScalarOp::TryFold {
                seed,
                arguments,
                body,
            } => {
                let state = &slots[arguments[0]];
                let next = Kind::result(state.clone(), Kind::Bottom);
                let mut wanted = vec![(*seed, state.clone()), (body.result, next)];
                if let Kind::Result(ok, _) = &slots[body.result] {
                    wanted.push((arguments[0], ok.as_ref().clone()));
                }
                wanted
            }
            ScalarOp::Task(TaskOp::Scope, Some(body)) => hint
                .map(|hint| (body.result, hint.clone()))
                .into_iter()
                .collect(),
            _ => vec![],
        }
    }
}

impl Sized {
    /// Let the step at `index` see each Int as a sized type that has to have one
    /// and that has known bounds which fit.
    pub(super) fn prepare(
        &mut self,
        index: usize,
        program: Program<'_>,
        slots: &mut [Kind],
    ) -> Undo {
        let mut undo = vec![];
        if let ScalarOp::LoopInput { item: false } | ScalarOp::FoldState = program.steps[index].op {
            let seed = program.steps[index].src;
            if !self.states.contains_key(&index)
                && program.readers[seed] == 1
                && let Some(kind) = program.hints[seed]
                    .as_ref()
                    .and_then(|hint| merged(&slots[seed], hint))
                && program.fits(seed, &kind, slots)
            {
                self.states.insert(index, kind);
            }
            return undo;
        }
        let mut wanted = program.wanted(index, slots);
        if let ScalarOp::Ascribe(_, Some(_)) = program.steps[index].op
            && let Some(state) = self.states.get(&index)
        {
            wanted.push((program.steps[index].src, state.clone()));
        }
        for (id, kind) in wanted {
            if program.fits(id, &kind, slots) {
                program.change(id, &kind, false, slots, &mut undo);
            }
        }
        undo
    }

    /// The type of the state that the step at `index` reads.
    pub(super) fn state(&self, index: usize, found: Kind) -> Kind {
        let wanted = self.states.get(&index);
        wanted
            .and_then(|wanted| merged(&found, wanted))
            .unwrap_or(found)
    }

    /// A step could not use its operands. If one of them comes from a loop that
    /// starts from an Int with known bounds, such as `0`, let that loop work on
    /// the sized type instead. Returns the first step to check again.
    pub(super) fn retype(
        &mut self,
        index: usize,
        program: Program<'_>,
        slots: &[Kind],
        error: &mut String,
    ) -> Option<usize> {
        let step = &program.steps[index];
        let visits = || VISITS;
        let mut start = None;
        // The arguments before this one were an Int until now.
        if let ScalarOp::Ascribe(_, Some(boundary)) = &step.op
            && matches!(boundary.either(), Some((_, Some(_))))
            && *slots[step.src].cell() == Kind::I64
        {
            let before = program.arguments(boundary, index);
            start = self.flip_arguments(before, program, slots, &mut visits());
        }
        for (id, kind) in program.wanted(index, slots) {
            start = start.or_else(|| self.flip(id, &kind, program, slots, &mut visits()));
        }
        if let Some(start) = start {
            self.first
                .entry(start)
                .or_insert_with(|| (index, error.clone()));
            return Some(start);
        }
        // The change did not help, so report the problem as it first appeared.
        if let Some((_, first)) = self.first.values().find(|(step, _)| index <= *step) {
            error.clone_from(first);
        }
        None
    }

    /// Find the loop that has to work on a sized type so that the value at `id` is one
    /// where `wanted` is, and change its state.
    fn flip(
        &mut self,
        id: usize,
        wanted: &Kind,
        program: Program<'_>,
        slots: &[Kind],
        visits: &mut usize,
    ) -> Option<usize> {
        *visits = visits.checked_sub(1)?;
        let target = merged(&slots[id], wanted)?;
        // An Int that is known not to fit, such as `255 + 1` beside a U8.
        if program.known(id, slots).is_some() && !program.within(id, &target, slots) {
            return None;
        }
        if let Some((src, part)) = program.projection(id, slots) {
            let whole = part.placed(&slots[src], target)?;
            return self.flip(src, &whole, program, slots, visits);
        }
        let step = program.step(id)?;
        let next = |body: usize| match &slots[body] {
            Kind::Transition(next, _) => next.clone(),
            _ => Kind::Bottom.into(),
        };
        let parts = match &step.op {
            ScalarOp::LoopInput { item: false } | ScalarOp::FoldState => {
                return self.change_state(id - 1, target, program, slots, visits);
            }
            // A call that would take I64 as well: all arguments change.
            ScalarOp::Ascribe(_, Some(boundary)) if boundary.either().is_some() => {
                match boundary.either() {
                    Some((_, None)) => {
                        let arguments = program.arguments(boundary, id - 1);
                        return self.flip_arguments(arguments, program, slots, visits);
                    }
                    _ => vec![(step.src, target)],
                }
            }
            ScalarOp::Recurse(callee, args) if callee.either.is_some() => {
                let arguments = args.iter().map(|id| id - 1).collect();
                return self.flip_arguments(arguments, program, slots, visits);
            }
            // A list of numbers that has no loop.
            ScalarOp::Constant(Scalar::Int(_), _) | ScalarOp::Text(TextOp::Length, _)
                if program.readers[id] == 1 && program.fits(id, &target, slots) =>
            {
                self.states.insert(id - 1, target);
                return Some(id - 1);
            }
            ScalarOp::Map { body, .. } if program.fits(body.result, &target.element()?, slots) => {
                self.states.insert(id - 1, target);
                return Some(id - 1);
            }
            ScalarOp::Repeat(repeat) => {
                let body = repeat.body.result;
                let state = repeat.state?;
                match (repeat.kind, &target) {
                    (Repetition::LoopFuel, Kind::Result(ok, error)) => vec![
                        (state, error.as_ref().clone()),
                        (body, Kind::Transition(next(body), ok.clone())),
                    ],
                    (Repetition::LoopDecreasing, _) => {
                        vec![(body, Kind::Transition(next(body), target.into()))]
                    }
                    (kind, _) if kind.collects() => vec![(state, target.element()?)],
                    _ => vec![(state, target)],
                }
            }
            ScalarOp::TryFold {
                arguments, body, ..
            } => match &target {
                Kind::Result(ok, _) => vec![
                    (arguments[0], ok.as_ref().clone()),
                    (body.result, target.clone()),
                ],
                _ => vec![],
            },
            ScalarOp::Map { body, .. } => vec![(body.result, target.element()?)],
            ScalarOp::Binary(Binary::Add | Binary::Sub | Binary::Mul, rhs) if target.sized() => {
                vec![(step.src, target.clone()), (*rhs, target)]
            }
            ScalarOp::Unary(Unary::Neg) => vec![(step.src, target)],
            ScalarOp::Sum(Sum::GetOr(other)) => {
                let part = match slots[step.src] {
                    Kind::Option(_) => Part::Some,
                    _ => Part::Ok,
                };
                let whole = part.placed(&slots[step.src], target.clone())?;
                vec![(step.src, whole), (*other, target)]
            }
            ScalarOp::Sum(Sum::Must) => {
                let part = match slots[step.src] {
                    Kind::Option(_) => Part::Some,
                    _ => Part::Ok,
                };
                vec![(step.src, part.placed(&slots[step.src], target)?)]
            }
            ScalarOp::RecordUpdate(_) => vec![(step.src, target)],
            ScalarOp::Text(TextOp::ConcatSeq, [Some(other), _]) => {
                vec![(step.src, target.clone()), (*other, target)]
            }
            ScalarOp::Text(TextOp::Reduce(_), _) => {
                vec![(step.src, Part::Item.placed(&slots[step.src], target)?)]
            }
            ScalarOp::Text(
                TextOp::Slice
                | TextOp::Filter
                | TextOp::Sort
                | TextOp::SortBy
                | TextOp::Reverse
                | TextOp::Distinct,
                _,
            ) => vec![(step.src, target)],
            ScalarOp::Text(TextOp::Table(op), args) => match (op, &slots[step.src], &target) {
                (TableOp::MapGet, Kind::Map(key, _), _) => {
                    vec![(step.src, Kind::Map(key.clone(), target.into()))]
                }
                (TableOp::MapInsert | TableOp::MapRemove, ..)
                | (TableOp::SetInsert | TableOp::SetRemove, ..) => {
                    let mut parts = vec![(step.src, target.clone())];
                    if let (Kind::Map(_, item), [_, Some(value)]) = (&target, args) {
                        parts.push((*value, item.as_ref().clone()));
                    }
                    parts
                }
                (TableOp::SetItems, ..) => {
                    vec![(step.src, Kind::Set(target.element()?.into()))]
                }
                (TableOp::MapEntries, ..) => match target.element()? {
                    Kind::Tuple(pair) if pair.len() == 2 => vec![(
                        step.src,
                        Kind::Map(pair[0].clone().into(), pair[1].clone().into()),
                    )],
                    _ => vec![],
                },
                _ => program.parts(id, &target)?,
            },
            _ => program.parts(id, &target)?,
        };
        parts
            .into_iter()
            .find_map(|(id, kind)| self.flip(id, &kind, program, slots, visits))
    }

    /// Let the checked arguments of one call be I64, if they all can.
    fn flip_arguments(
        &mut self,
        arguments: Vec<usize>,
        program: Program<'_>,
        slots: &[Kind],
        visits: &mut usize,
    ) -> Option<usize> {
        let first = arguments.iter().copied().min()?;
        let sized: Vec<_> = arguments
            .into_iter()
            .map(|at| (at, beside(&slots[program.steps[at].src], &Kind::I64)))
            .collect();
        for (at, kind) in &sized {
            let id = program.steps[*at].src;
            if !program.fits(id, kind, slots) {
                return self.flip(id, kind, program, slots, visits);
            }
        }
        self.states.extend(sized);
        Some(first)
    }

    /// The same for the results of the program.
    pub(super) fn retype_results(
        &mut self,
        results: impl Iterator<Item = usize>,
        program: Program<'_>,
        slots: &[Kind],
    ) -> Option<usize> {
        let mut results = results.filter_map(|id| Some((id, program.hints[id].as_ref()?)));
        results.find_map(|(id, wanted)| {
            let open = !program.fits(id, wanted, slots);
            let start = open.then(|| self.flip(id, wanted, program, slots, &mut VISITS.clone()));
            start.flatten()
        })
    }

    fn change_state(
        &mut self,
        input: usize,
        changed: Kind,
        program: Program<'_>,
        slots: &[Kind],
        visits: &mut usize,
    ) -> Option<usize> {
        let seed = program.steps[input].src;
        if program.fits(seed, &changed, slots) {
            // Another place of the same state may have changed before.
            let changed = match self.states.get(&input) {
                Some(known) => united(&changed, known),
                None => changed,
            };
            self.states.insert(input, changed.clone());
            // A signature that passed the starting value on has to agree.
            let mut start = input;
            let mut seed = seed;
            while let Some(step) = program.step(seed)
                && matches!(step.op, ScalarOp::Ascribe(_, Some(_)))
            {
                start = seed - 1;
                self.states.insert(start, changed.clone());
                seed = step.src;
            }
            return Some(start);
        }
        // The loop may start from the state of a loop around it.
        self.flip(seed, &changed, program, slots, visits)
    }
}

/// The function that converts a whole number to this type.
fn converter(kind: &Kind) -> String {
    match kind {
        Kind::Int(_) => "toInt".into(),
        kind => format!("to{kind}"),
    }
}

/// How large the numbers of a type can be. Converting to the larger type is the
/// repair that never stops the program.
fn width(kind: &Kind) -> usize {
    match kind {
        Kind::U8 => 0,
        Kind::Int(_) => 1,
        _ => 2,
    }
}

/// The converters to the two types, the one to the larger type first.
fn converters(a: &Kind, b: &Kind) -> [String; 2] {
    let both = [converter(a), converter(b)];
    let [a, b] = [a, b].map(width);
    let [first, second] = both;
    if a > b {
        [first, second]
    } else {
        [second, first]
    }
}

/// Whether two whole numbers have different types.
fn differ(a: &Kind, b: &Kind) -> bool {
    a.whole() && b.whole() && width(a) != width(b)
}

/// The message for an operation on two whole numbers of different types,
/// without their names.
pub(super) fn mixed(operation: &str, a: &Kind, b: &Kind) -> String {
    let [first, second] = converters(a, b);
    format!("{operation} cannot mix {a} and {b}; convert one of them with {first} or {second}")
}

/// The same for sequences and arrays.
fn mixed_items(operation: &str, a: &Kind, b: &Kind) -> String {
    let [first, second] = converters(a.cell(), b.cell());
    format!(
        "{operation} cannot mix {a} and {b}; convert one of them with {first} or {second}, as in map({first}, xs)"
    )
}

/// The same with both ways to write it, as in `x + toI64(n) or toInt(x) + n`.
fn both_ways(op: Binary, a: &Kind, b: &Kind, left: &str, right: &str) -> String {
    let write = |left: &str, right: &str| match op {
        Binary::Quotient | Binary::QuotientResult => format!("{}({left}, {right})", op.name()),
        _ => format!("{left} {} {right}", mutate::Operator::Binary(op).symbol()),
    };
    let as_a = write(left, &format!("{}({right})", converter(a)));
    let as_b = write(&format!("{}({left})", converter(b)), right);
    let (first, second) = if width(a) > width(b) {
        (as_a, as_b)
    } else {
        (as_b, as_a)
    };
    format!(
        "{} cannot mix {a} and {b}; write {first} or {second}",
        op.name()
    )
}

/// The same for a literal that the sized type of the other operand cannot hold.
fn too_large(op: Binary, sized: &Kind, [left, right]: [&str; 2], literal_first: bool) -> String {
    let literal = if literal_first { left } else { right };
    let convert = |text: &str| {
        if text == literal {
            text.into()
        } else {
            format!("toInt({text})")
        }
    };
    let symbol = mutate::Operator::Binary(op).symbol();
    let write = match op {
        Binary::Quotient | Binary::QuotientResult => {
            format!("{}({}, {})", op.name(), convert(left), convert(right))
        }
        _ => format!("{} {symbol} {}", convert(left), convert(right)),
    };
    format!("{literal} does not fit {sized}; write {write}")
}

/// The same for a call of a library function that takes two numbers.
fn call_both_ways(name: &str, a: &Kind, b: &Kind, left: &str, right: &str) -> String {
    let write = |left: &str, right: &str| match name {
        "range" => format!("{left}..<{right}"),
        "rangeThrough" => format!("{left}..={right}"),
        _ => format!("{name}({left}, {right})"),
    };
    let (sized, plain) = if a.integer() {
        let sized = write(&format!("toI64({left})"), right);
        (sized, write(left, &format!("toInt({right})")))
    } else {
        let sized = write(left, &format!("toI64({right})"));
        (sized, write(&format!("toInt({left})"), right))
    };
    let name = if name == "rangeThrough" {
        "range"
    } else {
        name
    };
    format!("{name} cannot mix {a} and {b}; write {sized} or {plain}")
}

/// How to convert a value of type `actual` where `expected` is needed.
pub(super) fn conversion(expected: &Kind, actual: &Kind, value: &str) -> Option<String> {
    let one = |expected: &Kind, actual: &Kind| {
        let plain = !matches!(expected, Kind::Int(Some(_)));
        (plain && differ(expected, actual)).then(|| converter(expected))
    };
    if let (Kind::Int(Some((low, high))), true) = (expected, actual.sized()) {
        return Some(format!("; write toInt[{low}..{high}]({value})"));
    }
    if let Some(name) = one(expected, actual) {
        let number = value
            .trim_start_matches('-')
            .bytes()
            .all(|b| b.is_ascii_digit());
        if number && !value.is_empty() && actual.integer() {
            return Some(format!("; {value} does not fit {expected}"));
        }
        return Some(format!("; write {name}({value})"));
    }
    if let (Some(a), Some(b)) = (expected.linear_element(), actual.linear_element()) {
        return one(a, b).map(|name| format!("; write map({name}, {value})"));
    }
    (merged(expected, actual).is_some() || merged(actual, expected).is_some())
        .then(|| apart(expected, actual))
}

/// Say that a part of two types differs, without saying which one.
fn apart(a: &Kind, b: &Kind) -> String {
    let text = format!("{a} {b}");
    let word = |name: &str| {
        text.split(|c: char| !c.is_alphanumeric())
            .any(|word| word == name)
    };
    let (sized, name) = if word("U8") {
        ("a U8", "toU8")
    } else {
        ("an I64", "toI64")
    };
    format!("; {sized} and an Int need {name} or toInt to convert one of them")
}

fn literal(program: Program<'_>, id: usize) -> bool {
    let step = program.step(id);
    step.is_some_and(|step| matches!(step.op, ScalarOp::Constant(..)))
}

/// Say how to convert the operands of a step that was refused because of a
/// sized type. `name` gives the source text of a slot.
pub(super) fn explain(
    error: String,
    index: usize,
    program: Program<'_>,
    slots: &[Kind],
    name: &dyn Fn(usize) -> Option<String>,
    accepts: impl Fn(&[Kind]) -> bool,
) -> String {
    let step = &program.steps[index];
    let text = |id| name(id).unwrap_or_else(|| "…".into());
    if let ScalarOp::Binary(op, rhs) = step.op {
        let (a, b) = (&slots[step.src], &slots[rhs]);
        let (x, y) = (a.cell(), b.cell());
        if differ(x, y) {
            let sides = [text(step.src), text(rhs)];
            let sides = [sides[0].as_str(), sides[1].as_str()];
            let large = |id: usize, other: &Kind| {
                literal(program, id) && slots[id].integer() && !program.within(id, other, slots)
            };
            let note = if large(rhs, x) || large(step.src, y) {
                let first = large(step.src, y);
                too_large(op, if first { y } else { x }, sides, first)
            } else if a.whole() && b.whole() {
                both_ways(op, a, b, sides[0], sides[1])
            } else {
                mixed_items(op.name(), a, b)
            };
            // Keep what the error says about where it happened.
            return match op.kind(a, b) {
                Err(plain) if error.contains(&plain) => error.replace(&plain, &note),
                _ => format!("line {}: {note}", step.line),
            };
        }
    }
    if ["toI64", "toInt", "toU8"]
        .iter()
        .any(|name| error.contains(name))
    {
        return error;
    }
    if let ScalarOp::Ascribe(_, Some(boundary)) = &step.op
        && let Some((name, Some(1))) = boundary.either()
        && let [first] = program.arguments(boundary, index)[..]
    {
        let ids = [program.steps[first].src, step.src];
        let [a, b] = ids.map(|id| &slots[id]);
        if differ(a, b) && [a, b].iter().all(|kind| **kind != Kind::U8) {
            let note = call_both_ways(name, a, b, &text(ids[0]), &text(ids[1]));
            let plain = [Kind::INT, Kind::I64].map(|kind| format!("expected {kind}, got {b}"));
            return match plain.iter().find(|plain| error.contains(*plain)) {
                Some(plain) => error.replace(plain, &note),
                None => format!("line {}: {note}", step.line),
            };
        }
    }
    let ids: Vec<_> = std::iter::once(step.src)
        .chain(step.op.operands())
        .collect();
    if let ScalarOp::Ascribe(..) = step.op
        && let Some(note) = program
            .wanted(index, slots)
            .first()
            .and_then(|(id, wanted)| conversion(wanted, &slots[*id], &text(*id)))
    {
        return error + &note;
    }
    let met = match &step.op {
        ScalarOp::Select { .. } | ScalarOp::Match(_) => context::branch_results(&step.op),
        ScalarOp::Collection(items) => items.to_vec(),
        _ => vec![],
    };
    // A literal that cannot have the type of the others.
    if let Some(sized) = met.iter().find(|&&id| slots[id].sized())
        && let Some(&large) = met.iter().find(|&&id| {
            slots[id].integer()
                && literal(program, id)
                && !program.within(id, &slots[*sized], slots)
        })
    {
        return format!("{error}; {} does not fit {}", text(large), slots[*sized]);
    }
    let first = |wanted: fn(&Kind) -> bool| {
        let bounded = |id| program.known(id, slots).is_some() || literal(program, id);
        met.iter()
            .copied()
            .find(|&id| wanted(&slots[id]) && !bounded(id))
    };
    if let (Some(sized), Some(plain)) = (first(Kind::sized), first(Kind::integer)) {
        let to = converter(&slots[sized]);
        return match (name(plain), name(sized)) {
            (Some(plain), Some(sized)) => {
                format!("{error}; write {to}({plain}) or toInt({sized})")
            }
            _ => format!(
                "{error}; write {to}(…) around the Int or toInt(…) around the {}",
                slots[sized]
            ),
        };
    }
    if let ScalarOp::Text(TextOp::Table(_), _) = step.op
        && let Some(note) = program
            .wanted(index, slots)
            .iter()
            .find_map(|(id, wanted)| conversion(wanted, &slots[*id], &text(*id)))
    {
        return error + &note;
    }
    // Would the operation accept Ints here?
    let mut plain = slots.to_vec();
    let mut changed = None;
    for &id in &ids {
        if plain[id].sized() {
            plain[id] = Kind::INT;
            changed.get_or_insert(id);
        }
    }
    if let Some(id) = changed
        && accepts(&plain)
    {
        return format!("{error}; write toInt({})", text(id));
    }
    let differs = |a: &Kind, b: &Kind| merged(a, b).is_some() || merged(b, a).is_some();
    let mut pairs = ids.iter().flat_map(|&a| ids.iter().map(move |&b| (a, b)));
    if let Some((a, b)) = pairs.find(|&(a, b)| differs(&slots[a], &slots[b])) {
        return error + &apart(&slots[a], &slots[b]);
    }
    error
}

impl Plan {
    /// Whether any type or name that a program gives can hold an I64. The text
    /// of a linked program leaves out the signatures of its helpers.
    pub(super) fn mentions_sized(
        source: &str,
        types: &crate::modules::variants::LinkedTypes,
    ) -> bool {
        Self::mentions(["I64", "toI64"], source, types)
            || types.arrays.values().any(|call| call.mentions_sized())
    }

    /// The same for a U8. An item of Bytes is one too, without any name.
    pub(super) fn mentions_u8(source: &str, types: &crate::modules::variants::LinkedTypes) -> bool {
        Self::mentions(["U8", "toU8"], source, types)
    }

    fn mentions(
        names: [&str; 2],
        source: &str,
        types: &crate::modules::variants::LinkedTypes,
    ) -> bool {
        let payloads = types.constructors.values().flat_map(|case| &case.payload);
        let helpers = types.helpers.values().flat_map(|helper| {
            helper
                .arguments
                .iter()
                .chain([&helper.result])
                .map(|annotation| &annotation.text)
        });
        let recursive = types.recursive.values().map(|function| &function.result);
        // A name such as `readI64LE` says nothing.
        let mentions = |text: &str| {
            text.contains(names[0])
                && crate::source::scan(text)
                    .tokens
                    .iter()
                    .any(|token| names.contains(&&text[token.span.clone()]))
        };
        let local = types.local_types.values();
        mentions(source)
            || local.map(|stated| &stated.ty).any(|ty| mentions(ty))
            || payloads
                .chain(helpers)
                .chain(recursive)
                .any(|ty| mentions(ty))
    }
}

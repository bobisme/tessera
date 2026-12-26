// structured conflict at src/composite/scalars/exact.rs
// base blob: 09475c471559a6cd27366da075ac5d458cadb48a
// side epoch blob: 2e3d7472fa5bf069fe6c2ff0df963efc9f4cca17
// side large-ints blob: 51784cff92562d24f9c43d12d0e51d1ceebd989d

//! Which Ints convert to F64 without rounding, whatever the input is.
//!
<<<<<<< epoch (current)
//! The type check refuses arithmetic that would convert any other Int, so no
//! implicit conversion ever rounds (bn-264m9). `÷` of two whole numbers
//! converts nothing: it rounds the exact quotient (`crate::ratio`).
use super::{
    Binary, Kind, Repetition, Scalar, ScalarOp, Step, Unary, context, mutate, regions::Region,
    sized, text::TextOp,
};
use std::collections::BTreeMap;
||||||| base
//! This needs only typed steps, so the type check can use it too: there, an
//! Int that is not provably exact will need a conversion (bn-264m9).
use super::{Binary, Kind, Scalar, ScalarOp, Step, text::TextOp};
=======
//! The type check refuses arithmetic that would convert any other Int, so no
//! implicit conversion ever rounds (bn-264m9). `÷` of two whole numbers
//! converts nothing: it rounds the exact quotient (`crate::ratio`).
use super::{
    Binary, Kind, Repetition, Scalar, ScalarOp, Step, Unary, context, mutate,
    regions::Region, sized, text::TextOp,
};
use std::collections::BTreeMap;
>>>>>>> large-ints (workspace changes)

type Range = (i64, i64);

/// Every whole number up to this size is a binary64 number.
const EXACT: i64 = 1 << 53;

/// Items are in memory, and a process has 2^47 bytes of it. Only `run` has
/// longer ranges without a list; `Binary::apply` checks the length of those.
pub(super) const LENGTH: Range = (0, 1 << 47);

/// How many steps back to look. `x + x` reads each of its steps twice.
const DEPTH: usize = 8;

pub(super) fn converts_exactly(slot: usize, steps: &[Step], slots: &[Kind]) -> bool {
    range(slot, steps, slots, DEPTH).is_some_and(|(low, high)| low >= -EXACT && high <= EXACT)
}

/// Bounds of an Int, or of every item of a collection, that hold in every run,
/// if the type or the step gives any.
fn range(slot: usize, steps: &[Step], slots: &[Kind], depth: usize) -> Option<Range> {
    let kind = slots[slot].cell();
    let declared = match *kind {
        Kind::Int(declared) => declared,
        Kind::I64 => None,
        Kind::U8 => kind.interval(),
        _ => return None,
    };
    declared.or_else(|| {
        let depth = depth.checked_sub(1)?;
        let step = steps.get(slot.checked_sub(1)?)?;
        let of = |slot| range(slot, steps, slots, depth);
        match step.op {
            ScalarOp::Constant(Scalar::Int(ref value), _) => {
                value.word_or_error().ok().map(|value| (value, value))
            }
            ScalarOp::Text(TextOp::Length, _) => Some(LENGTH),
            ScalarOp::Ascribe(..) => of(step.src),
            ScalarOp::Binary(op, rhs) => arithmetic(op, of(step.src)?, of(rhs)?),
            _ => None,
        }
    })
<<<<<<< epoch (current)
}

/// How many steps to visit when looking for the bounds of one operand.
const VISITS: usize = 256;

/// What the proofs read.
#[derive(Clone, Copy)]
pub(super) struct Facts<'a> {
    pub program: sized::Program<'a>,
    pub slots: &'a [Kind],
    /// The slot of the numbers of each `a..<b` and `a..=b`, with the slots of
    /// both ends.
    pub ranges: &'a BTreeMap<usize, [usize; 2]>,
}

/// Find the calls of the two library functions that make ranges.
pub(super) fn ranges(
    regions: &[Region],
    steps: &[Step],
    is_range: impl Fn(&str) -> bool,
) -> BTreeMap<usize, [usize; 2]> {
    let calls = regions.iter().filter(|region| is_range(&region.name));
    // The checks of the arguments come right before the body.
    let ends = |region: &Region| {
        let [low, high] = steps.get(region.body.checked_sub(2)?..region.body)? else {
            return None;
        };
        let checked = |step: &Step| matches!(step.op, ScalarOp::Ascribe(..));
        (checked(low) && checked(high)).then_some((region.end, [low.src, high.src]))
    };
    calls.filter_map(ends).collect()
}

/// How many errors one report has at most.
const SHOWN: usize = 20;

/// Refuse every place where arithmetic would convert an Int that may be
/// rounded. `name` gives the source text of a slot, if it has a short one.
pub(super) fn check(
    facts: Facts<'_>,
    name: &dyn Fn(usize) -> Option<String>,
) -> Result<(), String> {
    let Facts { program, slots, .. } = facts;
    let mut found: Vec<(usize, String, String)> = vec![];
    for (step, Step { src, op, .. }) in program.steps.iter().enumerate() {
        let (ScalarOp::Binary(op, rhs) | ScalarOp::Elementwise(op, rhs)) = op else {
            continue;
        };
        let real = |id: usize| *slots[id].cell() == Kind::Real;
        if !matches!(op, Binary::Add | Binary::Sub | Binary::Mul | Binary::Div) || !real(step + 1) {
            continue;
        }
        for (operand, other) in [(*src, *rhs), (*rhs, *src)] {
            if !slots[operand].cell().whole() || !real(other) || proved(facts, operand) {
                continue;
            }
            let Step {
                line, call_lines, ..
            } = &program.steps[step];
            let why = refusal(program, slots, *op, operand, other, name);
            // A helper without types is checked once for each call.
            if !found
                .iter()
                .any(|(at, known, _)| at == line && *known == why)
            {
                found.push((*line, why, crate::parser::call_note(call_lines, *line)));
            }
        }
    }
    if found.is_empty() {
        return Ok(());
    }
    found.sort_by_key(|(line, ..)| *line);
    found.truncate(SHOWN);
    let errors = found.into_iter();
    let errors = errors.map(|(line, why, calls)| format!("line {line}: {why}{calls}"));
    Err(errors.collect::<Vec<_>>().join("\n"))
}

fn refusal(
    program: sized::Program<'_>,
    slots: &[Kind],
    op: Binary,
    operand: usize,
    other: usize,
    name: &dyn Fn(usize) -> Option<String>,
) -> String {
    let step = operand.checked_sub(1).map(|at| &program.steps[at].op);
    if let Some(ScalarOp::Constant(Scalar::Int(value), _)) = step {
        return format!("no F64 is exactly {value}; write toF64({value}) for the nearest one");
    }
    let (kind, beside) = (&slots[operand], &slots[other]);
    let value = text(program, operand, name).unwrap_or_else(|| "…".into());
    // An array needs an array beside another one.
    let stacked = |items: String| match beside {
        Kind::Dense(..) => format!("stack({items})"),
        _ => items,
    };
    let fix = match kind {
        Kind::Dense(_, shape) if shape.len() == 2 => {
            format!("stack(map(i ↦ map(toF64, {value}[i]), 0..<length({value})))")
        }
        Kind::Dense(_, shape) if shape.len() > 2 => "toF64 around each number".into(),
        Kind::Dense(..) | Kind::Seq(_) => stacked(format!("map(toF64, {value})")),
        _ => format!("toF64({value})"),
    };
    let int = match kind.cell() {
        Kind::I64 => "an I64",
        _ => "an Int",
    };
    format!(
        "{} cannot mix {kind} and {beside}, since an F64 cannot hold every whole number above 2^53, and {int} can be larger; write {fix}",
        op.name()
    )
}

/// The source of a short operand.
fn text(
    program: sized::Program<'_>,
    id: usize,
    name: &dyn Fn(usize) -> Option<String>,
) -> Option<String> {
    let text = |id| text(program, id, name);
    if let Some(name) = name(id) {
        return Some(name);
    }
    let step = program.steps.get(id.checked_sub(1)?)?;
    match &step.op {
        ScalarOp::Field(field) => Some(format!("{}.{field}", text(step.src)?)),
        // Only an operand of its own needs brackets, so leave nested ones out.
        ScalarOp::Binary(op @ (Binary::Add | Binary::Sub | Binary::Mul), rhs) => {
            let symbol = mutate::Operator::Binary(*op).symbol();
            Some(format!("{} {symbol} {}", name(step.src)?, name(*rhs)?))
        }
        ScalarOp::Text(TextOp::Reduce(op), _) => {
            let total = if *op == Binary::Mul { "product" } else { "sum" };
            Some(format!("{total}({})", text(step.src)?))
        }
        _ => None,
    }
}

fn proved(facts: Facts<'_>, id: usize) -> bool {
    let whole = |value: i64| (value as f64) as i128 == i128::from(value);
    bounds(facts, id, &mut VISITS.clone())
        .is_some_and(|(low, high)| low >= -EXACT && high <= EXACT || low == high && whole(low))
}

/// Bounds of a whole number, or of every item of a collection, that hold in
/// every run, whatever a caller passes.
fn bounds(facts: Facts<'_>, id: usize, visits: &mut usize) -> Option<Range> {
    let Facts { program, slots, .. } = facts;
    *visits = visits.checked_sub(1)?;
    match slots[id].cell() {
        Kind::Int(Some(declared)) => return Some(*declared),
        Kind::U8 => return Kind::U8.interval(),
        Kind::Int(None) | Kind::I64 => {}
        _ => return None,
    }
    let step = program.steps.get(id.checked_sub(1)?)?;
    let mut any = |ids: &[usize]| {
        ids.iter()
            .map(|&id| bounds(facts, id, visits))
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
        ScalarOp::Text(TextOp::Length, _) => Some(LENGTH),
        ScalarOp::Ascribe(..) if let Some(ends) = facts.ranges.get(&id) => any(ends),
        // A declared Int may have any value, whatever this call passes.
        ScalarOp::Ascribe(_, Some(boundary)) if boundary.declares_int() => None,
        ScalarOp::Ascribe(ty, None) if sized::names_int(ty) => None,
        ScalarOp::Ascribe(..)
        | ScalarOp::ToSeq
        | ScalarOp::Unary(Unary::ToInt | Unary::ToI64)
        | ScalarOp::Text(
            TextOp::Slice
            | TextOp::Filter
            | TextOp::Sort
            | TextOp::SortBy
            | TextOp::Reverse
            | TextOp::Distinct,
            _,
        )
        | ScalarOp::MapItem
        | ScalarOp::FoldItem
        | ScalarOp::LoopInput { item: true }
            if slots[step.src].cell().whole() =>
        {
            any(&[step.src]).or_else(|| built(facts, id, visits))
        }
        ScalarOp::Repeat(repeat) if matches!(repeat.kind, Repetition::Fold | Repetition::Scan) => {
            // A counter or an index: each item adds an amount with bounds.
            let body = &program.steps[repeat.body.result.checked_sub(1)?];
            let ScalarOp::Binary(Binary::Add, rhs) = body.op else {
                return None;
            };
            let state = repeat.state?;
            let step = match (body.src == state, rhs == state) {
                (true, false) => rhs,
                (false, true) => body.src,
                _ => return None,
            };
            let added = arithmetic(Binary::Mul, any(&[step])?, LENGTH)?;
            arithmetic(Binary::Add, any(&[repeat.seed?])?, added)
        }
        ScalarOp::Boundary(block) => any(&[block.result]),
        ScalarOp::Collection(items) => any(items),
        ScalarOp::Map { body, .. } => any(&[body.result]),
        ScalarOp::Unary(Unary::Neg) => {
            let (low, high) = any(&[step.src])?;
            Some((high.checked_neg()?, low.checked_neg()?))
        }
        ScalarOp::Select { .. } | ScalarOp::Match(_) => any(&context::branch_results(&step.op)),
        ScalarOp::Binary(op, rhs) | ScalarOp::Elementwise(op, rhs) => {
            let (a, b) = (any(&[step.src])?, any(&[*rhs])?);
            if *op == Binary::Quotient {
                // No divisor makes a whole number larger.
                let most = a.0.checked_abs()?.max(a.1.checked_abs()?);
                return Some((-most, most));
            }
            arithmetic(*op, a, b)
        }
        ScalarOp::Text(TextOp::Reduce(Binary::Add), _) => {
            arithmetic(Binary::Mul, any(&[step.src])?, LENGTH)
        }
        _ => built(facts, id, visits),
    }
}

/// The same for a part of a value that is built in place.
fn built(facts: Facts<'_>, id: usize, visits: &mut usize) -> Option<Range> {
    let Facts { program, slots, .. } = facts;
    let (src, part) = program.projection(id, slots)?;
    let mut found = None;
    for id in program.built(src, part, slots)? {
        let (low, high) = bounds(facts, id, visits)?;
        let (a, b) = found.unwrap_or((low, high));
        found = Some((low.min(a), high.max(b)));
    }
    found
||||||| base
=======
}

/// How many steps to visit when looking for the bounds of one operand.
const VISITS: usize = 256;

/// What the proofs read.
#[derive(Clone, Copy)]
pub(super) struct Facts<'a> {
    pub program: sized::Program<'a>,
    pub slots: &'a [Kind],
    /// The slot of the numbers of each `a..<b` and `a..=b`, with the slots of
    /// both ends.
    pub ranges: &'a BTreeMap<usize, [usize; 2]>,
}

/// Find the calls of the two library functions that make ranges.
pub(super) fn ranges(
    regions: &[Region],
    steps: &[Step],
    is_range: impl Fn(&str) -> bool,
) -> BTreeMap<usize, [usize; 2]> {
    let calls = regions.iter().filter(|region| is_range(&region.name));
    // The checks of the arguments come right before the body.
    let ends = |region: &Region| {
        let [low, high] = steps.get(region.body.checked_sub(2)?..region.body)? else {
            return None;
        };
        Some((region.end, [low.src, high.src]))
    };
    calls.filter_map(ends).collect()
}

/// How many errors one report has at most.
const SHOWN: usize = 20;

/// Refuse every place where arithmetic would convert an Int that may be
/// rounded. `name` gives the source text of a slot, if it has a short one.
pub(super) fn check(
    facts: Facts<'_>,
    name: &dyn Fn(usize) -> Option<String>,
) -> Result<(), String> {
    let Facts { program, slots, .. } = facts;
    let mut found: Vec<(usize, String, String)> = vec![];
    for (step, Step { src, op, .. }) in program.steps.iter().enumerate() {
        let (ScalarOp::Binary(op, rhs) | ScalarOp::Elementwise(op, rhs)) = op else {
            continue;
        };
        let real = |id: usize| *slots[id].cell() == Kind::Real;
        if !matches!(op, Binary::Add | Binary::Sub | Binary::Mul | Binary::Div) || !real(step + 1) {
            continue;
        }
        for (operand, other) in [(*src, *rhs), (*rhs, *src)] {
            if !slots[operand].cell().whole() || !real(other) || proved(facts, operand) {
                continue;
            }
            let Step {
                line, call_lines, ..
            } = &program.steps[step];
            let why = refusal(program, slots, *op, operand, other, name);
            // A helper without types is checked once for each call.
            if !found.iter().any(|(at, known, _)| at == line && *known == why) {
                found.push((*line, why, crate::parser::call_note(call_lines, *line)));
            }
        }
    }
    if found.is_empty() {
        return Ok(());
    }
    found.sort_by_key(|(line, ..)| *line);
    found.truncate(SHOWN);
    let errors = found.into_iter();
    let errors = errors.map(|(line, why, calls)| format!("line {line}: {why}{calls}"));
    Err(errors.collect::<Vec<_>>().join("\n"))
}

fn refusal(
    program: sized::Program<'_>,
    slots: &[Kind],
    op: Binary,
    operand: usize,
    other: usize,
    name: &dyn Fn(usize) -> Option<String>,
) -> String {
    let step = operand.checked_sub(1).map(|at| &program.steps[at].op);
    if let Some(ScalarOp::Constant(Scalar::Int(value), _)) = step {
        return format!("no F64 is exactly {value}; write toF64({value}) for the nearest one");
    }
    let (kind, beside) = (&slots[operand], &slots[other]);
    let value = text(program, operand, name).unwrap_or_else(|| "…".into());
    // An array needs an array beside another one.
    let stacked = |items: String| match beside {
        Kind::Dense(..) => format!("stack({items})"),
        _ => items,
    };
    let fix = match kind {
        Kind::Dense(_, shape) if shape.len() == 2 => {
            format!("stack(map(i ↦ map(toF64, {value}[i]), 0..<length({value})))")
        }
        Kind::Dense(_, shape) if shape.len() > 2 => "toF64 around each number".into(),
        Kind::Dense(..) | Kind::Seq(_) => stacked(format!("map(toF64, {value})")),
        _ => format!("toF64({value})"),
    };
    let int = match kind.cell() {
        Kind::I64 => "an I64",
        _ => "an Int",
    };
    format!(
        "{} cannot mix {kind} and {beside}, since an F64 cannot hold every whole number above 2^53, and {int} can be larger; write {fix}",
        op.name()
    )
}

/// The source of a short operand.
fn text(
    program: sized::Program<'_>,
    id: usize,
    name: &dyn Fn(usize) -> Option<String>,
) -> Option<String> {
    let text = |id| text(program, id, name);
    if let Some(name) = name(id) {
        return Some(name);
    }
    let step = program.steps.get(id.checked_sub(1)?)?;
    match &step.op {
        ScalarOp::Field(field) => Some(format!("{}.{field}", text(step.src)?)),
        // Only an operand of its own needs brackets, so leave nested ones out.
        ScalarOp::Binary(op @ (Binary::Add | Binary::Sub | Binary::Mul), rhs) => {
            let symbol = mutate::Operator::Binary(*op).symbol();
            Some(format!("{} {symbol} {}", name(step.src)?, name(*rhs)?))
        }
        ScalarOp::Text(TextOp::Reduce(op), _) => {
            let total = if *op == Binary::Mul { "product" } else { "sum" };
            Some(format!("{total}({})", text(step.src)?))
        }
        _ => None,
    }
}

fn proved(facts: Facts<'_>, id: usize) -> bool {
    let whole = |value: i64| (value as f64) as i128 == i128::from(value);
    bounds(facts, id, &mut VISITS.clone()).is_some_and(|(low, high)| {
        low >= -EXACT && high <= EXACT || low == high && whole(low)
    })
}

/// Bounds of a whole number, or of every item of a collection, that hold in
/// every run, whatever a caller passes.
fn bounds(facts: Facts<'_>, id: usize, visits: &mut usize) -> Option<Range> {
    let Facts { program, slots, .. } = facts;
    *visits = visits.checked_sub(1)?;
    match slots[id].cell() {
        Kind::Int(Some(declared)) => return Some(*declared),
        Kind::U8 => return Kind::U8.interval(),
        Kind::Int(None) | Kind::I64 => {}
        _ => return None,
    }
    let step = program.steps.get(id.checked_sub(1)?)?;
    let mut any = |ids: &[usize]| {
        ids.iter()
            .map(|&id| bounds(facts, id, visits))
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
        ScalarOp::Text(TextOp::Length, _) => Some(LENGTH),
        ScalarOp::Ascribe(..) if let Some(ends) = facts.ranges.get(&id) => any(ends),
        // A declared Int may have any value, whatever this call passes.
        ScalarOp::Ascribe(_, Some(boundary)) if boundary.declares_int() => None,
        ScalarOp::Ascribe(ty, None) if sized::names_int(ty) => None,
        ScalarOp::Ascribe(..)
        | ScalarOp::ToSeq
        | ScalarOp::Unary(Unary::ToInt | Unary::ToI64)
        | ScalarOp::Text(
            TextOp::Slice
            | TextOp::Filter
            | TextOp::Sort
            | TextOp::SortBy
            | TextOp::Reverse
            | TextOp::Distinct,
            _,
        )
        | ScalarOp::MapItem
        | ScalarOp::FoldItem
        | ScalarOp::LoopInput { item: true }
            if slots[step.src].cell().whole() =>
        {
            any(&[step.src]).or_else(|| built(facts, id, visits))
        }
        ScalarOp::Repeat(repeat) if matches!(repeat.kind, Repetition::Fold | Repetition::Scan) => {
            // A counter or an index: each item adds an amount with bounds.
            let body = &program.steps[repeat.body.result.checked_sub(1)?];
            let ScalarOp::Binary(Binary::Add, rhs) = body.op else {
                return None;
            };
            let state = repeat.state?;
            let step = match (body.src == state, rhs == state) {
                (true, false) => rhs,
                (false, true) => body.src,
                _ => return None,
            };
            let added = arithmetic(Binary::Mul, any(&[step])?, LENGTH)?;
            arithmetic(Binary::Add, any(&[repeat.seed?])?, added)
        }
        ScalarOp::Boundary(block) => any(&[block.result]),
        ScalarOp::Collection(items) => any(items),
        ScalarOp::Map { body, .. } => any(&[body.result]),
        ScalarOp::Unary(Unary::Neg) => {
            let (low, high) = any(&[step.src])?;
            Some((high.checked_neg()?, low.checked_neg()?))
        }
        ScalarOp::Select { .. } | ScalarOp::Match(_) => any(&context::branch_results(&step.op)),
        ScalarOp::Binary(op, rhs) | ScalarOp::Elementwise(op, rhs) => {
            let (a, b) = (any(&[step.src])?, any(&[*rhs])?);
            if *op == Binary::Quotient {
                // No divisor makes a whole number larger.
                let most = a.0.checked_abs()?.max(a.1.checked_abs()?);
                return Some((-most, most));
            }
            arithmetic(*op, a, b)
        }
        ScalarOp::Text(TextOp::Reduce(Binary::Add), _) => {
            arithmetic(Binary::Mul, any(&[step.src])?, LENGTH)
        }
        _ => built(facts, id, visits),
    }
}

/// The same for a part of a value that is built in place.
fn built(facts: Facts<'_>, id: usize, visits: &mut usize) -> Option<Range> {
    let Facts { program, slots, .. } = facts;
    let (src, part) = program.projection(id, slots)?;
    let mut found = None;
    for id in program.built(src, part, slots)? {
        let (low, high) = bounds(facts, id, visits)?;
        let (a, b) = found.unwrap_or((low, high));
        found = Some((low.min(a), high.max(b)));
    }
    found
>>>>>>> large-ints (workspace changes)
}

pub(super) fn arithmetic(op: Binary, (a, b): Range, (c, d): Range) -> Option<Range> {
    Some(match op {
        Binary::Add => (a.checked_add(c)?, b.checked_add(d)?),
        Binary::Sub => (a.checked_sub(d)?, b.checked_sub(c)?),
        Binary::Mul => {
            let corners = [(a, c), (a, d), (b, c), (b, d)].map(|(x, y)| x.checked_mul(y));
            let [w, x, y, z] = corners;
            let corners = [w?, x?, y?, z?];
            (*corners.iter().min()?, *corners.iter().max()?)
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every result of two numbers in the ranges is in the range of the result.
    #[test]
    fn arithmetic_holds_for_every_number_in_the_ranges() {
        let ranges = || (-4..=4).flat_map(|low| (low..=4).map(move |high| (low, high)));
        for (left, right) in ranges().flat_map(|left| ranges().map(move |right| (left, right))) {
            let results = |op: fn(i64, i64) -> i64| {
                let all: Vec<_> = (left.0..=left.1)
                    .flat_map(|a| (right.0..=right.1).map(move |b| op(a, b)))
                    .collect();
                (*all.iter().min().unwrap(), *all.iter().max().unwrap())
            };
            let exact = |op| arithmetic(op, left, right).unwrap();
            assert_eq!(exact(Binary::Add), results(|a, b| a + b));
            assert_eq!(exact(Binary::Sub), results(|a, b| a - b));
            assert_eq!(exact(Binary::Mul), results(|a, b| a * b));
        }
        for op in [Binary::Add, Binary::Mul] {
            assert_eq!(arithmetic(op, (0, i64::MAX), (0, 2)), None);
        }
        assert_eq!(arithmetic(Binary::Sub, (i64::MIN, 0), (0, 1)), None);
    }
}

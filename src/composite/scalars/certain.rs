//! Failures that are certain, for `check` (bn-1nc8n).
//!
//! The walk runs a program whose inputs are unknown. A step whose operands are all
//! known goes through the interpreter; a few others say enough with the ranges and
//! lengths of theirs. What fails then fails for every input that gets there.
//!
//! `check` refuses a program only if each run of `main` gets there: no program that
//! can end well is refused. Where the walk is not sure, it says nothing.
use super::{
    Binary, Block, Evaluation, Exit, FailureClass, Kind, Plan, Repetition, Scalar, ScalarOp, Step,
    Sum, TextOp, Unary, limits, patterns, shown,
};
use crate::{ExecutionFailure, ExecutionLimits, parser::call_note, source};
use std::{collections::BTreeSet, ops::Range};

/// For one step that is evaluated here.
const LIMITS: ExecutionLimits = ExecutionLimits {
    work: Some(10_000),
    memory: Some(200_000),
    require_termination: false,
};
const MAX: i128 = i64::MAX as i128;
/// Steps walked or evaluated in one program.
const FUEL: usize = 200_000;
/// What the evaluation of a whole loop costs besides its steps.
const LOOP_FUEL: usize = 1_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cause {
    Requires,
    Ensures,
    Assert,
    /// A loop whose size is negative or does not get smaller.
    Size,
    Division,
    Bounds,
    /// `must` of `None` or `Err`.
    Must,
    /// Each branch fails for one of the causes above.
    Branches,
    Other,
    /// A whole number past 64 bits. `check` says nothing until each Int has
    /// 64 bits (bn-2ejx2).
    TooLarge,
}

impl Cause {
    /// The failures that edition 1 refuses, all in this place. `check` gives a note
    /// for any other.
    fn refused(self) -> bool {
        !matches!(self, Self::Other | Self::TooLarge)
    }

    fn of(failure: &ExecutionFailure) -> Self {
        let operation = failure.operation.as_deref();
        match failure.class {
            // Nothing else stops them. The total on the way may go past what fits.
            _ if matches!(operation, Some("sum" | "product")) => Self::TooLarge,
            _ if failure.message.contains("overflow") => Self::TooLarge,
            FailureClass::Precondition if operation == Some("requires") => Self::Requires,
            FailureClass::Postcondition if operation == Some("ensures") => Self::Ensures,
            FailureClass::Bounds => Self::Bounds,
            _ if operation == Some("must") => Self::Must,
            _ if operation == Some("assert") => Self::Assert,
            _ if operation == Some("loopDecreasing") => Self::Size,
            FailureClass::Arithmetic if failure.message == "division by zero" => Self::Division,
            _ => Self::Other,
        }
    }
}

/// How sure it is that a run gets to a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Reach {
    /// A condition stands in a function that is called.
    Called,
    /// A condition stands in the checked definition.
    Condition,
    Always,
}

#[derive(Debug)]
struct Finding {
    reach: Reach,
    step: usize,
    cause: Cause,
    what: String,
    /// What a false clause reads, as far as it is known.
    values: Vec<(usize, String)>,
}

/// What `check` says of a definition.
pub(crate) struct Certain {
    /// Every run of the program fails here, for a cause that is refused.
    pub fatal: bool,
    /// `line N: what`, with the calls that led there.
    pub message: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    /// Goes on, if nothing fails.
    Falls,
    /// Always leaves the function.
    Leaves,
    Fails(Cause),
}

/// How a block may be left before its end without a failure.
type Exits = u8;
/// By `?`, to the end of the function around it.
const RETURN: Exits = 1;
/// By a request to stop the program, or by the scheduler. No function holds this.
const STOP: Exits = 2;

struct Walk<'a> {
    plan: &'a Plan,
    run: Evaluation<'a, 'static, 'static>,
    known: Vec<bool>,
    ints: Vec<(i128, i128)>,
    lens: Vec<(i128, i128)>,
    found: Vec<Finding>,
    /// The line where the checked definition begins. Those of what it calls are before it.
    entry: usize,
    fuel: usize,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum Linear {
    Constant(i128),
    /// A part of the state of a loop, plus a number.
    State(Vec<usize>, i128),
}

impl Plan {
    fn certain_failures(&self, entry: usize) -> Vec<Finding> {
        let inputs = [];
        let (ints, lens) = self.slots.iter().map(limits_of).unzip();
        let mut walk = Walk {
            plan: self,
            run: self.probe(&inputs),
            known: vec![false; self.slots.len()],
            ints,
            lens,
            found: vec![],
            entry,
            fuel: FUEL,
        };
        walk.known[0] = self.inputs.is_empty();
        walk.block(0..self.steps.len(), Reach::Always);
        walk.found
    }

    /// The certain failures of the program, or of the function `name` of it.
    pub(crate) fn certain(&self, source: &str, name: Option<&str>) -> Vec<Certain> {
        // The checked definition is the last one of the linked text.
        let begins = |row: &str| row.starts_with(|c: char| !c.is_whitespace() && c != '#');
        let rows = source.lines().collect::<Vec<_>>();
        let entry = (rows.iter()).rposition(|row| begins(row) && row.contains('←'));
        let entry = entry.map_or(0, |at| at + 1);
        let mut seen = BTreeSet::new();
        let mut all = vec![];
        for found in self.certain_failures(entry) {
            let step = &self.steps[found.step];
            let always = found.reach == Reach::Always;
            let fatal = always && name.is_none() && found.cause.refused();
            // The place to change for a broken `requires` is the call.
            let (line, calls) = match step.call_lines.split_first() {
                Some((call, calls)) if found.cause == Cause::Requires => (*call, calls),
                _ => (step.line, step.call_lines.as_slice()),
            };
            // A failure inside of a called function has its own note there.
            if found.cause == Cause::TooLarge
                || found.reach == Reach::Called
                || line < entry && !fatal
            {
                continue;
            }
            let what = match found.cause {
                Cause::Requires | Cause::Ensures => self.clause(&found, source),
                _ => None,
            };
            let what = what.unwrap_or(found.what);
            let when = match (always, name) {
                (true, None) => "this always stops the program",
                (true, Some(name)) => &format!("every call of {name} stops the program here"),
                _ => "this stops the program whenever it is reached",
            };
            let message = format!("line {line}: {when}: {what}{}", call_note(calls, line));
            if seen.insert(message.clone()) {
                all.push(Certain { fatal, message });
            }
        }
        all
    }

    /// `half needs n > 0, and n is 0 here`, for a clause that is false.
    fn clause(&self, found: &Finding, source: &str) -> Option<String> {
        let at = found.step;
        let step = &self.steps[at];
        let ScalarOp::Contract { predicate, result } = &step.op else {
            return None;
        };
        let site = step.origin.as_ref();
        let line = site.map_or(step.line, |site| site.line);
        let row = source.lines().nth(line.saturating_sub(1)).unwrap_or("");
        let row = row.get(site.map_or(0, |site| site.end)..).unwrap_or("");
        let tokens = source::scan(row).tokens;
        let end = tokens.last().map_or(0, |token| token.span.end);
        let clause = row[..end].trim();
        let inside = |region: &&super::regions::Region| (region.body..region.end).contains(&at);
        let callee = (self.regions.iter().filter(inside)).max_by_key(|region| region.depth);
        let callee = callee.map_or("the program", |region| &region.name);
        if result.is_some() {
            return Some(format!("the result of {callee} breaks `ensures {clause}`"));
        }
        // The names of the parameters that the clause reads and whose values are known.
        let mut values = vec![];
        let header = self.names.iter().map(|(_, header, _)| *header);
        let header = header.filter(|header| *header <= line).max();
        for token in &tokens {
            let word = &row[token.span.clone()];
            let named = self.names.iter().filter(|(name, at, slot)| {
                name == word
                    && Some(*at) == header
                    && predicate
                        .steps
                        .clone()
                        .any(|i| self.reads(i).contains(slot))
            });
            let slots: BTreeSet<_> = named.map(|(.., slot)| *slot).collect();
            let [slot] = slots.into_iter().collect::<Vec<_>>()[..] else {
                continue;
            };
            if let Some((_, value)) = found.values.iter().find(|(at, _)| *at == slot) {
                let value = format!("{word} is {value}");
                if !values.contains(&value) {
                    values.push(value);
                }
            }
        }
        Some(if values.is_empty() {
            format!("{callee} needs {clause}, which is false here")
        } else {
            format!("{callee} needs {clause}, and {} here", values.join(" and "))
        })
    }

    /// The slots that a step reads, without those of its blocks.
    fn reads(&self, at: usize) -> Vec<usize> {
        let step = &self.steps[at];
        let own = !matches!(
            step.op,
            ScalarOp::Argument(_)
                | ScalarOp::Constant(..)
                | ScalarOp::Collection(_)
                | ScalarOp::Product(..)
                | ScalarOp::Construct(..)
                | ScalarOp::Interpolate(_)
                | ScalarOp::Boundary(_)
                | ScalarOp::Contract { .. }
                | ScalarOp::LoopInput { .. }
                | ScalarOp::MapItem
                | ScalarOp::FoldItem
                | ScalarOp::FoldState
                | ScalarOp::MapErrInput
                | ScalarOp::Sum(Sum::None)
        );
        let mut slots: Vec<_> = step.op.operands().collect();
        slots.extend(own.then_some(step.src));
        if let ScalarOp::Repeat(repeat) = &step.op {
            slots.extend(repeat.seed);
            slots.extend(repeat.offsets);
        }
        if let ScalarOp::TryFold { seed, .. } = &step.op {
            slots.push(*seed);
        }
        if let ScalarOp::MapErr { input, .. } = &step.op {
            slots.push(*input);
        }
        if let Some(super::ranges::Note::Range { count, low, .. }) = self.ranges.get(at) {
            slots.push(*count);
            slots.extend(*low);
        }
        slots
    }
}

impl Walk<'_> {
    fn fails(&mut self, step: usize, reach: Reach, cause: Cause, what: impl Into<String>) -> End {
        let what = what.into();
        self.found.push(Finding {
            reach,
            step,
            cause,
            what,
            values: vec![],
        });
        End::Fails(cause)
    }

    /// Behind a condition at this step.
    fn below(&self, i: usize, reach: Reach) -> Reach {
        if self.plan.steps[i].line >= self.entry {
            reach.min(Reach::Condition)
        } else {
            Reach::Called
        }
    }

    fn set(&mut self, slot: usize, value: Scalar) {
        match &value {
            Scalar::Int(n) => {
                if let Ok(n) = n.word_or_error() {
                    self.ints[slot] = (n.into(), n.into());
                }
            }
            Scalar::Seq(items) => self.lens[slot] = (items.len() as i128, items.len() as i128),
            _ => {}
        }
        self.run.values[slot] = value;
        self.known[slot] = true;
    }

    fn copy(&mut self, from: usize, to: usize) {
        self.known[to] = self.known[from];
        self.ints[to] = self.ints[from];
        self.lens[to] = self.lens[from];
        if self.known[from] {
            self.run.values[to] = self.run.values[from].clone();
        }
    }

    /// The end of the block, and how it may be left before that.
    fn block(&mut self, range: Range<usize>, mut reach: Reach) -> (End, Exits) {
        let mut exits = 0;
        for i in self.plan.block_steps(range).collect::<Vec<_>>() {
            if self.fuel == 0 {
                return (End::Falls, RETURN | STOP);
            }
            self.fuel -= 1;
            let (end, leaves) = self.step(i, reach);
            if leaves != 0 {
                reach = reach.min(Reach::Condition);
                exits |= leaves;
            }
            if end != End::Falls {
                return (if exits == 0 { end } else { End::Falls }, exits);
            }
        }
        (End::Falls, exits)
    }

    fn step(&mut self, i: usize, reach: Reach) -> (End, Exits) {
        let plan = self.plan;
        let step = &plan.steps[i];
        let (src, slot) = (step.src, i + 1);
        const ON: (End, Exits) = (End::Falls, 0);
        match &step.op {
            ScalarOp::Argument(_) | ScalarOp::LoopInput { .. } => ON,
            ScalarOp::Select { arms } => {
                if self.known[src] {
                    let arm = &arms[usize::from(!self.run.values[src].boolean())];
                    let end = self.block(arm.steps.clone(), reach);
                    self.copy(arm.result, slot);
                    return end;
                }
                let below = self.below(i, reach);
                let ends = (arms.each_ref()).map(|arm| self.block(arm.steps.clone(), below));
                self.join(i, &ends, reach)
            }
            ScalarOp::Logical { rhs, and } => {
                let known = self.known[src];
                if known && self.run.values[src].boolean() != *and {
                    self.copy(src, slot);
                    return ON;
                }
                let below = if known { reach } else { self.below(i, reach) };
                let (end, exits) = self.block(rhs.steps.clone(), below);
                // `unknown and false` is false.
                let decides =
                    self.known[rhs.result] && self.run.values[rhs.result].boolean() != *and;
                if known || end == End::Falls && exits == 0 && decides {
                    self.copy(rhs.result, slot);
                }
                (if known { end } else { End::Falls }, exits)
            }
            ScalarOp::Chain(links) => {
                let (mut last, mut reach, mut exits, mut open) = (src, reach, 0, false);
                for link in links {
                    if self.known[last] && !self.run.values[last].boolean() {
                        self.set(slot, Scalar::Bool(false));
                        return (End::Falls, exits);
                    }
                    if !self.known[last] {
                        open = true;
                        reach = self.below(i, reach);
                    }
                    let (end, leaves) = self.block(link.steps.clone(), reach);
                    exits |= leaves;
                    if end != End::Falls {
                        return (if open { End::Falls } else { end }, exits);
                    }
                    last = link.result;
                }
                if !open {
                    self.copy(last, slot);
                }
                (End::Falls, exits)
            }
            ScalarOp::Match(branch) => {
                let mut open = !self.known[src];
                let mut ends = vec![];
                for (arm, blocks) in branch.arms.iter().zip(branch.blocks.as_chunks::<2>().0) {
                    if self.known[src] && !arm.pattern.matches(&self.run.values[src]) {
                        continue;
                    }
                    let [guard, body] = blocks;
                    let below = if open { self.below(i, reach) } else { reach };
                    let (end, before) = self.block(guard.steps.clone(), below);
                    if end != End::Falls && !open {
                        return (end, before);
                    }
                    if arm.guarded && self.known[guard.result] && !open {
                        if !self.run.values[guard.result].boolean() {
                            continue;
                        }
                    } else if arm.guarded {
                        open = true;
                    }
                    let below = if open || before != 0 {
                        self.below(i, reach)
                    } else {
                        reach
                    };
                    let (end, exits) = self.block(body.steps.clone(), below);
                    let end = if before == 0 { end } else { End::Falls };
                    ends.push((end, exits | before));
                    if !open {
                        self.copy(body.result, slot);
                        return ends[0];
                    }
                }
                self.join(i, &ends, reach)
            }
            ScalarOp::Boundary(block) => {
                let (end, exits) = self.block(block.steps.clone(), reach);
                if end == End::Falls && exits == 0 {
                    self.copy(block.result, slot);
                }
                // Here a `?` ends, but not a request to stop.
                let end = if end == End::Leaves { End::Falls } else { end };
                (end, exits & STOP)
            }
            // Only tests have it, and what it runs is meant to fail.
            ScalarOp::ExpectFailure { .. } => ON,
            ScalarOp::Contract { predicate, result } => {
                let (end, exits) = self.block(predicate.steps.clone(), reach);
                if end == End::Falls
                    && exits == 0
                    && self.known[predicate.result]
                    && !self.run.values[predicate.result].boolean()
                {
                    let cause = if result.is_some() {
                        Cause::Ensures
                    } else {
                        Cause::Requires
                    };
                    let end = self.fails(i, reach, cause, "");
                    let read = predicate.steps.clone().flat_map(|i| plan.reads(i));
                    let outer = read.filter(|slot| {
                        self.known[*slot]
                            && !predicate.steps.contains(&slot.wrapping_sub(1))
                            && !plan.slots[*slot].is_secret()
                    });
                    let values = outer.map(|slot| (slot, shown(&self.run.values[slot])));
                    self.found.last_mut().expect("it was added").values = values.collect();
                    return (end, 0);
                }
                (end, exits)
            }
            ScalarOp::Repeat(repeat) if repeat.kind == Repetition::LoopDecreasing => {
                self.shrinking(i, reach)
            }
            op if !op.nested().is_empty() => {
                if let Some(end) = self.whole(i, reach) {
                    return end;
                }
                let waits = matches!(
                    op,
                    ScalarOp::Task(..) | ScalarOp::TaskPair(_) | ScalarOp::TaskGroup(_)
                );
                let mut exits = if waits { STOP } else { 0 };
                let below = self.below(i, reach);
                for block in op.nested() {
                    exits |= self.block(block.steps.clone(), below).1;
                }
                if let ScalarOp::Map { .. } = op {
                    self.lens[slot] = self.lens[src];
                }
                (End::Falls, exits)
            }
            ScalarOp::Task(..) | ScalarOp::Channel(..) | ScalarOp::Stream(_) => (End::Falls, STOP),
            ScalarOp::Host(op, _) if op.interruptible() => (End::Falls, STOP),
            ScalarOp::Sum(Sum::Propagate) if !self.known[src] => (End::Falls, RETURN),
            ScalarOp::Sum(_) | ScalarOp::Shrinks(_) => self.value(i, reach),
            op if op.only_makes_value() => self.value(i, reach),
            _ => ON,
        }
    }

    /// What follows from the arms that are possible.
    fn join(&mut self, i: usize, ends: &[(End, Exits)], reach: Reach) -> (End, Exits) {
        let exits = ends.iter().fold(0, |all, (_, exits)| all | exits);
        let causes: Vec<_> = (ends.iter())
            .filter_map(|(end, _)| match end {
                End::Fails(cause) => Some(*cause),
                _ => None,
            })
            .collect();
        if exits == 0 && !ends.is_empty() && causes.len() == ends.len() {
            let weaker = causes.into_iter().find(|cause| !cause.refused());
            let cause = weaker.unwrap_or(Cause::Branches);
            let end = self.fails(i, reach, cause, "every branch here fails");
            return (end, 0);
        }
        let leaves = ends.iter().any(|(end, _)| *end == End::Leaves);
        (End::Falls, exits | if leaves { RETURN } else { 0 })
    }

    /// A step with blocks that sees only known values and has no effect.
    fn whole(&mut self, i: usize, reach: Reach) -> Option<(End, Exits)> {
        let plan = self.plan;
        let start = plan.steps[i].op.first_nested_step()?;
        let pure = |op: &ScalarOp| {
            (op.only_makes_value() && !matches!(op, ScalarOp::Text(TextOp::RealCall, _)))
                || matches!(
                    op,
                    ScalarOp::Select { .. }
                        | ScalarOp::Logical { .. }
                        | ScalarOp::Chain(_)
                        | ScalarOp::Match(_)
                        | ScalarOp::Boundary(_)
                        | ScalarOp::Repeat(_)
                        | ScalarOp::Map {
                            parallel: false,
                            ..
                        }
                        | ScalarOp::TryFold { .. }
                        | ScalarOp::Contract { .. }
                        | ScalarOp::MapErr { .. }
                        | ScalarOp::MapErrInput
                        | ScalarOp::MapItem
                        | ScalarOp::LoopInput { .. }
                        | ScalarOp::FoldItem
                        | ScalarOp::FoldState
                        | ScalarOp::Shrinks(_)
                        | ScalarOp::Sum(_)
                )
        };
        let all = start..i + 1;
        for at in all.clone() {
            let op = &plan.steps[at].op;
            if !pure(op) || matches!(op, ScalarOp::Argument(_)) {
                return None;
            }
            let outer = |slot: usize| slot <= start;
            if plan
                .reads(at)
                .into_iter()
                .any(|slot| outer(slot) && !self.known[slot])
            {
                return None;
            }
        }
        let cost = all.len() + LOOP_FUEL;
        self.fuel = self.fuel.checked_sub(cost)?;
        Some(self.evaluate(i, all, reach))
    }

    fn evaluate(&mut self, i: usize, range: Range<usize>, reach: Reach) -> (End, Exits) {
        self.run.meter = limits::Meter::new(LIMITS);
        let result = if range.len() == 1 {
            // Without the notes on ranges, which read more.
            (self
                .plan
                .evaluate_step::<false>(i, &mut self.run, &mut |_| {}))
            .map(|value| self.run.values[i + 1] = value)
        } else {
            let range = range.clone();
            (self.plan).evaluate_steps::<false>(range, &mut self.run, &mut |_| {})
        };
        match result {
            Ok(()) => {
                let value = self.run.values[i + 1].clone();
                self.set(i + 1, value);
                (End::Falls, 0)
            }
            Err(Exit::Return(_)) => (End::Leaves, 0),
            Err(Exit::Failure(failure)) if failure.class != FailureClass::ResourceLimit => {
                // The step inside of a loop that failed.
                let same = |step: &Step| {
                    failure.operation.as_deref() == Some(step.op.name())
                        && failure.declaration.as_deref() == step.origin.as_ref()
                        && failure.call.as_deref() == step.call.as_ref()
                };
                let at = range.clone().find(|&at| same(&self.plan.steps[at]));
                let cause = Cause::of(&failure);
                (
                    self.fails(at.unwrap_or(i), reach, cause, failure.message),
                    0,
                )
            }
            Err(_) => (End::Falls, 0),
        }
    }

    fn value(&mut self, i: usize, reach: Reach) -> (End, Exits) {
        let plan = self.plan;
        let (step, slot) = (&plan.steps[i], i + 1);
        let src = step.src;
        // The results of `exp` and the like belong to the library of a machine.
        if matches!(step.op, ScalarOp::Text(TextOp::RealCall, _)) {
            return (End::Falls, 0);
        }
        if plan.reads(i).into_iter().all(|slot| self.known[slot]) {
            return self.evaluate(i, i..i + 1, reach);
        }
        let whole = |slot: usize| plan.slots[slot].whole();
        let mut fails: Option<(Cause, String)> = None;
        match &step.op {
            ScalarOp::Collection(items) => {
                self.lens[slot] = (items.len() as i128, items.len() as i128)
            }
            ScalarOp::Ascribe(..) | ScalarOp::ToSeq => {
                self.lens[slot] = self.lens[src];
                if whole(src) && whole(slot) {
                    let (a, b) = (self.ints[src], self.ints[slot]);
                    let both = (a.0.max(b.0), a.1.min(b.1));
                    if both.0 > both.1 {
                        fails = Some((Cause::Other, "no value has the type here".into()));
                    }
                    self.ints[slot] = both;
                }
            }
            ScalarOp::Unary(Unary::ToRange(lo, hi)) => {
                let a = self.ints[src];
                let both = (a.0.max((*lo).into()), a.1.min((*hi).into()));
                if both.0 > both.1 {
                    fails = Some((Cause::Other, format!("no value is in {lo}..{hi}")));
                }
                self.ints[slot] = both;
            }
            ScalarOp::Binary(Binary::Div, rhs)
                if self.known[*rhs]
                    && matches!(self.run.values[*rhs], Scalar::Real(0.0) | Scalar::F32(0.0)) =>
            {
                fails = Some((Cause::Division, "division by zero".into()));
            }
            ScalarOp::Binary(op, rhs) if whole(src) && whole(*rhs) => {
                let (a, b) = (self.ints[src], self.ints[*rhs]);
                let truth = match op {
                    Binary::Quotient if b == (0, 0) => {
                        fails = Some((Cause::Division, "division by zero".into()));
                        None
                    }
                    Binary::Add => {
                        self.ints[slot] = (a.0.saturating_add(b.0), a.1.saturating_add(b.1));
                        None
                    }
                    Binary::Sub => {
                        self.ints[slot] = (a.0.saturating_sub(b.1), a.1.saturating_sub(b.0));
                        None
                    }
                    Binary::Less => decided(a.1 < b.0, a.0 >= b.1),
                    Binary::LessEqual => decided(a.1 <= b.0, a.0 > b.1),
                    Binary::Greater => decided(a.0 > b.1, a.1 <= b.0),
                    Binary::GreaterEqual => decided(a.0 >= b.1, a.1 < b.0),
                    Binary::Equal => decided(false, a.1 < b.0 || b.1 < a.0),
                    Binary::Unequal => decided(a.1 < b.0 || b.1 < a.0, false),
                    _ => None,
                };
                if let Some(truth) = truth {
                    self.set(slot, Scalar::Bool(truth));
                }
            }
            ScalarOp::Text(TextOp::Length, _) => {
                self.ints[slot] = self.lens[src];
                if self.lens[src].0 == self.lens[src].1 {
                    self.set(slot, Scalar::int(self.lens[src].0 as i64));
                }
            }
            ScalarOp::Text(TextOp::Index, [Some(index), _]) if whole(*index) => {
                let (at, len) = (self.ints[*index], self.lens[src]);
                if at.1 < 0 || at.0 >= len.1 {
                    let index = span(at);
                    let what = if at.1 < 0 {
                        format!("index {index} is below 0")
                    } else {
                        format!(
                            "index {index} is out of bounds, the length is {}",
                            span(len)
                        )
                    };
                    fails = Some((Cause::Bounds, what));
                }
            }
            ScalarOp::Text(TextOp::Slice, [Some(from), Some(to)]) if whole(*from) && whole(*to) => {
                let (a, b, len) = (self.ints[*from], self.ints[*to], self.lens[src]);
                if a.1 < 0 || b.1 < 0 || a.0 > b.1 || b.0 > len.1 {
                    let what = format!("slice {} to {} is out of bounds", span(a), span(b));
                    fails = Some((Cause::Bounds, what));
                }
            }
            _ => {}
        }
        match fails {
            Some((cause, what)) => (self.fails(i, reach, cause, what), 0),
            None => (End::Falls, 0),
        }
    }

    /// The first round of a loop with its start, and what holds for any round.
    fn shrinking(&mut self, i: usize, reach: Reach) -> (End, Exits) {
        if let Some(end) = self.whole(i, reach) {
            return end;
        }
        let plan = self.plan;
        let ScalarOp::Repeat(repeat) = &plan.steps[i].op else {
            unreachable!()
        };
        let (Some(state), Some((previous, now))) = (repeat.state, repeat.size) else {
            return (End::Falls, 0);
        };
        let body = &repeat.body;
        // The values that a round can give, in any round.
        let mut leaves = vec![];
        self.leaves(body.result, &mut leaves);
        let size = plan.definition(now).map(|step| step.src);
        // A known change of the size that is not down, for a round that goes on.
        let more = |next: usize| match self.linear(size?, state, &[])? {
            Linear::Constant(_) => Some(0),
            Linear::State(path, _) => match self.linear(next, state, &path)? {
                Linear::State(same, more) => (same == path && more >= 0).then_some(more),
                Linear::Constant(_) => None,
            },
        };
        let bad: Vec<_> = (leaves.iter())
            .filter(|(stop, ..)| !stop)
            .filter_map(|(_, next, at)| Some((*at, more(*next)?)))
            .collect();
        let all = !leaves.is_empty() && bad.len() == leaves.len();
        if !all {
            let below = self.below(i, reach);
            for (at, _) in bad {
                let what = "the size of the loop is not smaller in the next round";
                self.fails(at, below, Cause::Size, what);
            }
        }
        if let Some(seed) = repeat.seed {
            self.copy(seed, state);
        }
        self.copy(plan.steps[i].src, previous);
        let before = self.found.len();
        let (end, exits) = self.block(body.steps.clone(), reach);
        // A place that the first round may not reach can be right in a later one.
        let mut first = self.found.split_off(before);
        first.retain(|found| found.reach == reach);
        if reach == Reach::Always || end != End::Falls {
            self.found.extend(first);
        }
        if end != End::Falls {
            return (end, exits);
        }
        if all && exits == 0 {
            let what = "the size of the loop never gets smaller";
            return (self.fails(i, reach, Cause::Size, what), 0);
        }
        // Any round. It takes no value from the first one.
        for slot in [state, previous]
            .into_iter()
            .chain(body.steps.start + 1..=body.steps.end)
        {
            self.known[slot] = false;
            (self.ints[slot], self.lens[slot]) = limits_of(&plan.slots[slot]);
        }
        let later = self.block(body.steps.clone(), self.below(i, reach)).1;
        (End::Falls, exits | later)
    }

    /// Whether a value of the round stops the loop, its slot, and the step that makes it.
    fn leaves(&self, slot: usize, to: &mut Vec<(bool, usize, usize)>) {
        let Some(step) = self.plan.definition(slot) else {
            return;
        };
        match &step.op {
            ScalarOp::Transition { stop } => to.push((*stop, step.src, slot - 1)),
            ScalarOp::Select { arms } => arms.iter().for_each(|arm| self.leaves(arm.result, to)),
            ScalarOp::Boundary(Block { result, .. }) => self.leaves(*result, to),
            ScalarOp::Ascribe(..) => self.leaves(step.src, to),
            ScalarOp::Match(branch) => (branch.blocks.as_chunks::<2>().0.iter())
                .for_each(|regions| self.leaves(regions[1].result, to)),
            _ => to.push((true, slot, slot - 1)),
        }
    }

    /// The part `path` of a value as a part of the state plus a number.
    fn linear(&self, slot: usize, state: usize, path: &[usize]) -> Option<Linear> {
        if slot == state {
            return Some(Linear::State(path.to_vec(), 0));
        }
        let plan = self.plan;
        let step = plan.definition(slot)?;
        let deeper = |index: usize| [&[index], path].concat();
        match &step.op {
            ScalarOp::Constant(Scalar::Int(n), _) => {
                Some(Linear::Constant(n.word_or_error().ok()?.into()))
            }
            ScalarOp::Ascribe(..) => self.linear(step.src, state, path),
            ScalarOp::Boundary(block) => self.linear(block.result, state, path),
            ScalarOp::Field(name) | ScalarOp::MatchProject(patterns::Projection::Field(name)) => {
                let (index, _) = plan.slots[step.src].field(name)?;
                self.linear(step.src, state, &deeper(index))
            }
            ScalarOp::Product(_, slots) if let Some((first, rest)) = path.split_first() => {
                self.linear(*slots.get(*first)?, state, rest)
            }
            ScalarOp::Binary(op @ (Binary::Add | Binary::Sub), rhs) => {
                let sign = if *op == Binary::Add { 1 } else { -1 };
                match (
                    self.linear(step.src, state, path)?,
                    self.linear(*rhs, state, path)?,
                ) {
                    (Linear::State(path, a), Linear::Constant(b)) => {
                        Some(Linear::State(path, a + sign * b))
                    }
                    (Linear::Constant(a), Linear::State(path, b)) if sign == 1 => {
                        Some(Linear::State(path, a + b))
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

fn decided(yes: bool, no: bool) -> Option<bool> {
    yes.then_some(true).or(no.then_some(false))
}

fn span((low, high): (i128, i128)) -> String {
    if low == high {
        low.to_string()
    } else {
        format!("from {low} to {high}")
    }
}

/// The smallest and largest value of a whole number, and those of a length.
fn limits_of(kind: &Kind) -> ((i128, i128), (i128, i128)) {
    let far = i128::MAX / 4;
    let ints = kind.interval();
    let ints = ints.map_or((-far, far), |(low, high)| (low.into(), high.into()));
    let lens = match kind {
        Kind::Dense(_, shape) if let Some(Some(n)) = shape.first() => (*n as i128, *n as i128),
        _ => (0, MAX),
    };
    (ints, lens)
}

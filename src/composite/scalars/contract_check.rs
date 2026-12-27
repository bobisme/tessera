//! Look for an input that breaks a scalar contract. `tessera check` and the
//! editor both use this search. It runs the checked interpreter on a fixed list
//! of inputs, so it can refute a contract but never proves one unless the
//! argument types are small enough to try every value.
use super::adequacy::{Regions, Samples, evaluate, product};
use super::*;
use crate::ExecutionLimits;
use crate::modules::{Definition, Linked, Project};
use std::path::Path;

const MAX_STEPS: usize = 4096;
const MAX_INPUTS: usize = 256;
/// Try every value of an integer range up to this size.
const MAX_RANGE: i128 = 256;
const MAX_LITERALS: usize = 8;
/// Limits for one input. An input that exceeds them counts as not tried.
const LIMITS: ExecutionLimits = ExecutionLimits {
    work: Some(10_000),
    memory: Some(20_000),
    require_termination: false,
};

/// What the search established about one definition's contract.
#[derive(Debug, PartialEq, Eq)]
pub enum ContractOutcome {
    /// An input broke a clause, or no call can ever succeed.
    Failed(String),
    /// No input broke a clause. The text says how many were tried.
    Passed(String),
    /// Nothing was learned, with the reason.
    NotChecked(String),
}

#[derive(Debug)]
pub struct ContractCheck {
    pub definition: String,
    /// One-based line to report: the broken clause, or the definition.
    pub line: usize,
    pub outcome: ContractOutcome,
}

impl ContractCheck {
    pub fn failed(&self) -> bool {
        matches!(self.outcome, ContractOutcome::Failed(_))
    }

    /// The finding without its definition or location.
    pub fn message(&self) -> String {
        match &self.outcome {
            ContractOutcome::Failed(text) | ContractOutcome::Passed(text) => text.clone(),
            ContractOutcome::NotChecked(reason) => format!("contract not checked: {reason}"),
        }
    }
}

use ContractOutcome::*;

impl Project {
    /// Check every scalar contract in `file`. Definitions that depend on a hole
    /// are skipped, because they are already reported as incomplete.
    pub fn check_scalar_contracts(&self, file: &Path) -> Vec<ContractCheck> {
        self.files[file]
            .module
            .definitions
            .iter()
            .filter(|def| def.has_scalar_contract() && !def.is_hole())
            .filter(|def| {
                let target = crate::modules::Target {
                    module: file.to_owned(),
                    definition: Some(def.name.text.clone()),
                };
                !self.reachable(&target).iter().any(|target| {
                    self.definition(target).is_some_and(Definition::is_hole)
                        && !self.has_host_provider(target)
                })
            })
            .map(|def| {
                let (line, outcome) = self.check_scalar_contract(file, def);
                ContractCheck {
                    definition: def.name.text.clone(),
                    line: line.unwrap_or(def.name.line + 1),
                    outcome,
                }
            })
            .collect()
    }

    fn check_scalar_contract(
        &self,
        file: &Path,
        def: &Definition,
    ) -> (Option<usize>, ContractOutcome) {
        let ensures = def
            .clauses
            .iter()
            .filter(|clause| clause.text.starts_with("ensures"))
            .count();
        if ensures == 0 {
            return (
                None,
                NotChecked("it has no `ensures` clause to test".into()),
            );
        }
        let linked = match self.link_definition(file, def) {
            Ok(linked) => linked,
            Err(error) => return (None, NotChecked(error)),
        };
        let ordered = match linked.scalar_plan() {
            Ok(ordered) => ordered,
            Err(error) => return (None, NotChecked(error)),
        };
        let plan = ordered.scalar_plan();
        if let Some(reason) = plan.untestable() {
            return (None, NotChecked(reason));
        }
        let regions = match Regions::new(plan, def.clauses.len() - ensures, ensures) {
            Ok(regions) => regions,
            Err(reason) => return (None, NotChecked(reason.into())),
        };
        let literals = plan.literals();
        let mut domains = vec![];
        for kind in &plan.inputs {
            let Some(domain) = samples(kind, &literals) else {
                let reason = format!("cannot choose example values of type {kind}");
                return (None, NotChecked(reason));
            };
            domains.push(domain);
        }
        let (inputs, exhaustive) = product(&domains, MAX_INPUTS);
        Search {
            plan,
            regions,
            linked: &linked,
            def,
        }
        .run(&inputs, exhaustive)
    }
}

/// Inputs that did not reach a verdict, with the first one described.
#[derive(Default)]
struct Tally {
    count: usize,
    first: String,
}

impl Tally {
    fn add(&mut self, describe: impl FnOnce() -> String) {
        if self.count == 0 {
            self.first = describe();
        }
        self.count += 1;
    }
}

enum Verdict {
    Held,
    Rejected,
    /// The body failed, so there is no result for a clause to describe.
    Stopped(ExecutionFailure),
    /// A clause failed while being evaluated.
    Undecided(ExecutionFailure),
    TooLong,
    Broken(Scalar, ExecutionFailure),
}

struct Search<'a> {
    plan: &'a Plan,
    regions: Regions,
    linked: &'a Linked,
    def: &'a Definition,
}

impl Search<'_> {
    fn run(&self, inputs: &[Vec<Scalar>], exhaustive: bool) -> (Option<usize>, ContractOutcome) {
        let mut held = 0;
        let mut rejected = 0;
        let mut long = 0;
        let mut stopped = Tally::default();
        let mut undecided = Tally::default();
        for input in inputs {
            let because = |failure: ExecutionFailure| {
                format!(
                    "{} ({})",
                    self.describe(input),
                    self.linked.execution_failure(failure).message
                )
            };
            match self.verdict(input) {
                Verdict::Held => held += 1,
                Verdict::Rejected => rejected += 1,
                Verdict::TooLong => long += 1,
                Verdict::Stopped(failure) => stopped.add(|| because(failure)),
                Verdict::Undecided(failure) => undecided.add(|| because(failure)),
                Verdict::Broken(result, failure) => {
                    let failure = self.linked.execution_failure(failure);
                    let line = failure.declaration.map(|span| span.line);
                    let clause = self
                        .def
                        .clauses
                        .iter()
                        .find(|clause| Some(clause.line + 1) == line)
                        .map_or("ensures", |clause| clause.text.trim());
                    let text = format!(
                        "refuted: {} returns {}, which breaks `{clause}`",
                        self.describe(input),
                        shown(&result)
                    );
                    return (line, Failed(text));
                }
            }
        }
        let decided = exhaustive && undecided.count == 0 && long == 0;
        let tried = match inputs.len() {
            1 => "the only input".into(),
            n => format!("all {n} inputs tried"),
        };
        let outcome = if held > 0 {
            let mut text = if decided {
                let scope = if rejected > 0 {
                    " that `requires` allows"
                } else {
                    ""
                };
                match held + stopped.count {
                    1 => format!("checked for the only input{scope}"),
                    n => format!("checked for all {n} inputs{scope}"),
                }
            } else {
                let noun = if held == 1 { "input" } else { "inputs" };
                format!("no counterexample in {held} {noun}; not proved")
            };
            for (tally, what) in [
                (&stopped, "failed before returning"),
                (&undecided, "could not be judged because a clause failed"),
            ] {
                if tally.count > 0 {
                    text += &format!("; {} more {what}, first {}", tally.count, tally.first);
                }
            }
            if long > 0 {
                text += &format!("; {long} more took too long");
            }
            Passed(text)
        } else if rejected == inputs.len() {
            if exhaustive {
                Failed("no input satisfies `requires`".into())
            } else {
                NotChecked(format!("`requires` rejected {tried}"))
            }
        } else if decided {
            // Every admitted input was tried and none returns.
            Failed(format!(
                "every input fails before returning, first {}",
                stopped.first
            ))
        } else if undecided.count > 0 {
            NotChecked(format!("a clause failed, first {}", undecided.first))
        } else if stopped.count > 0 {
            let allowed = if rejected > 0 {
                "every input tried that `requires` allows"
            } else {
                &tried
            };
            NotChecked(format!(
                "{allowed} failed before returning, first {}",
                stopped.first
            ))
        } else {
            NotChecked("the inputs tried took too long".into())
        };
        (None, outcome)
    }

    fn verdict(&self, input: &[Scalar]) -> Verdict {
        let Regions {
            before_body,
            after_body,
            result_slot,
        } = self.regions;
        let result_slot = result_slot.expect("contract has a guarantee");
        let mut run = self.plan.probe(input);
        run.meter = limits::Meter::new(LIMITS);
        let long = |failure: &ExecutionFailure| failure.class == FailureClass::ResourceLimit;
        match evaluate(self.plan, &mut run, 0..before_body) {
            Ok(_) => {}
            Err(failure) if long(&failure) => return Verdict::TooLong,
            Err(failure) if failure.class == FailureClass::Precondition => {
                return Verdict::Rejected;
            }
            Err(failure) => return Verdict::Undecided(failure),
        }
        match evaluate(self.plan, &mut run, before_body..after_body) {
            Ok(None) => {}
            Ok(Some(value)) => run.values[result_slot] = value,
            Err(failure) if long(&failure) => return Verdict::TooLong,
            Err(failure) => return Verdict::Stopped(failure),
        }
        match evaluate(self.plan, &mut run, after_body..self.plan.steps.len()) {
            Ok(_) => Verdict::Held,
            Err(failure) if long(&failure) => Verdict::TooLong,
            Err(failure) if failure.class == FailureClass::Postcondition => {
                Verdict::Broken(run.values[result_slot].clone(), failure)
            }
            Err(failure) => Verdict::Undecided(failure),
        }
    }

    fn describe(&self, input: &[Scalar]) -> String {
        let names = self
            .def
            .parameters
            .iter()
            .flatten()
            .map(|name| name.text.as_str())
            .collect::<Vec<_>>();
        if input.is_empty() {
            return format!("{}()", self.def.name.text);
        }
        input
            .iter()
            .enumerate()
            .map(|(i, value)| match names.get(i) {
                Some(name) if names.len() == input.len() => format!("{name} = {}", shown(value)),
                _ => format!("argument {} = {}", i + 1, shown(value)),
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Write numbers and lists as they are typed in a program.
fn shown(value: &Scalar) -> String {
    let list = |items: &[Scalar]| items.iter().map(shown).collect::<Vec<_>>().join(", ");
    match value {
        Scalar::Real(x) => format!("{x:?}"),
        Scalar::F32(x) => format!("{x:?}"),
        Scalar::Seq(items) => format!("[{}]", list(items)),
        Scalar::Tuple(items) => format!("({})", list(items)),
        Scalar::Option(Some(value)) => format!("Some({})", shown(value)),
        Scalar::Result(Ok(value)) => format!("Ok({})", shown(value)),
        Scalar::Result(Err(value)) => format!("Err({})", shown(value)),
        Scalar::Variant(id, case, items) if !id.opaque => match list(items) {
            items if items.is_empty() => case.to_string(),
            items => format!("{case}({items})"),
        },
        value => value.to_string(),
    }
}

/// Fixed example values. F64 values are finite: a program's input cannot be NaN or
/// infinite.
fn samples(kind: &Kind, literals: &[Scalar]) -> Option<Samples> {
    let mut exhaustive = false;
    let mut values = vec![];
    let mut add = |value: Scalar| {
        if !values.contains(&value) {
            values.push(value);
        }
    };
    match kind {
        Kind::Unit => {
            exhaustive = true;
            add(Scalar::Unit);
        }
        Kind::Bool => {
            exhaustive = true;
            add(Scalar::Bool(false));
            add(Scalar::Bool(true));
        }
        Kind::Int(_) | Kind::I64 | Kind::U8 => {
            let (lo, hi) = kind.interval().unwrap_or((i64::MIN, i64::MAX));
            exhaustive = i128::from(hi) - i128::from(lo) < MAX_RANGE;
            let literals = literals.iter().filter_map(|value| match value {
                Scalar::Int(n) => n.word_or_error().ok(),
                _ => None,
            });
            adequacy::INTS
                .into_iter()
                .chain([lo, hi])
                .chain(literals.flat_map(|n| [n, n.saturating_sub(1), n.saturating_add(1)]))
                .chain(exhaustive.then_some(lo..=hi).into_iter().flatten())
                .filter(|n| (lo..=hi).contains(n))
                .for_each(|n| add(Scalar::int(n)));
        }
        Kind::Real | Kind::F32 => {
            let real = |x: f64| match kind {
                Kind::Real => Scalar::Real(x),
                _ => Scalar::F32(x as f32),
            };
            for x in [0.0, 1.0, -1.0, 0.5, 0.25, -2.5, 3.0] {
                add(real(x));
            }
            for value in literals {
                match value {
                    Scalar::Real(x) => add(real(*x)),
                    Scalar::F32(x) => add(real(f64::from(*x))),
                    Scalar::Int(n) if let Ok(n) = n.word_or_error() => add(real(n as f64)),
                    _ => {}
                }
            }
            let max = match kind {
                Kind::Real => f64::MAX,
                _ => f64::from(f32::MAX),
            };
            add(real(max));
            add(real(-max));
        }
        Kind::Rune => ['a', '0', ' ', 'é']
            .map(Scalar::Rune)
            .into_iter()
            .for_each(add),
        Kind::String => {
            for text in ["", "a", "ab", " ", "12", "é"] {
                add(Scalar::String(text.into()));
            }
            for value in literals {
                if matches!(value, Scalar::String(_)) {
                    add(value.clone());
                }
            }
        }
        Kind::Option(item) => {
            let item = samples(item, literals)?;
            exhaustive = item.exhaustive;
            add(Scalar::Option(None));
            for value in item.values {
                add(Scalar::Option(Some(value.into())));
            }
        }
        Kind::Seq(item) => {
            let items = samples(item, literals)?.values;
            let seq = |at: &[usize]| {
                let items = at.iter().map(|&i| items[i % items.len()].clone());
                Scalar::Seq(items.collect())
            };
            add(seq(&[]));
            for order in [
                &[1, 0][..],
                &[0, 1],
                &[0, 2],
                &[1, 1],
                &[2, 0, 1],
                &[1, 2, 0],
                &[3, 1, 4, 1],
            ] {
                add(seq(order));
            }
            for i in 0..items.len().min(12) {
                add(seq(&[i]));
            }
        }
        Kind::Tuple(items) => {
            let domains = items
                .iter()
                .map(|kind| samples(kind, literals))
                .collect::<Option<Vec<_>>>()?;
            let (cases, all) = product(&domains, MAX_INPUTS);
            exhaustive = all;
            cases
                .into_iter()
                .for_each(|case| add(Scalar::Tuple(case.into())));
        }
        Kind::Record(fields) => {
            let domains = fields
                .iter()
                .map(|(_, kind)| samples(kind, literals))
                .collect::<Option<Vec<_>>>()?;
            let (cases, all) = product(&domains, MAX_INPUTS);
            exhaustive = all;
            for case in cases {
                let names = fields.iter().map(|(name, _)| name.as_str().into());
                add(Scalar::Record(names.zip(case).collect()));
            }
        }
        _ => return None,
    }
    Some(Samples { values, exhaustive })
}

impl Plan {
    /// Numbers and strings written in the program, which often mark the
    /// boundaries that a contract is about.
    fn literals(&self) -> Vec<Scalar> {
        let mut found = vec![];
        for step in &self.steps {
            if let ScalarOp::Constant(value, _) = &step.op
                && matches!(
                    value,
                    Scalar::Int(_) | Scalar::Real(_) | Scalar::F32(_) | Scalar::String(_)
                )
                && !found.contains(value)
                && found.len() < MAX_LITERALS
            {
                found.push(value.clone());
            }
        }
        found
    }

    /// Why this program cannot be run on example inputs. Only operations known
    /// to be pure, and whose memory the meter bounds, are allowed.
    fn untestable(&self) -> Option<String> {
        if self.has_secret_data() {
            return Some("it handles secret data".into());
        }
        if self.steps.len() > MAX_STEPS {
            return Some(format!("it has more than {MAX_STEPS} steps"));
        }
        let repeats = self
            .steps
            .iter()
            .any(|step| matches!(step.op, ScalarOp::Repeat(_) | ScalarOp::TryFold { .. }));
        for step in &self.steps {
            if let Some(effect) = step.op.effect() {
                return Some(format!("it performs {effect}"));
            }
            let allowed = match &step.op {
                ScalarOp::Argument(_)
                | ScalarOp::Constant(..)
                | ScalarOp::Collection(_)
                | ScalarOp::Product(..)
                | ScalarOp::Ascribe(..)
                | ScalarOp::ToSeq
                | ScalarOp::Field(_)
                | ScalarOp::RecordUpdate(_)
                | ScalarOp::MatchProject(_)
                | ScalarOp::Match(_)
                | ScalarOp::Unary(_)
                | ScalarOp::Binary(..)
                | ScalarOp::Elementwise(..)
                | ScalarOp::Sum(_)
                | ScalarOp::Boundary(_)
                | ScalarOp::Contract { .. }
                | ScalarOp::MapErrInput
                | ScalarOp::MapErr { .. }
                | ScalarOp::Map { .. }
                | ScalarOp::ParSum
                | ScalarOp::MapItem
                | ScalarOp::FoldItem
                | ScalarOp::FoldState
                | ScalarOp::TryFold { .. }
                | ScalarOp::Select { .. }
                | ScalarOp::Logical { .. }
                | ScalarOp::Chain(_)
                | ScalarOp::Repeat(_)
                | ScalarOp::LoopInput { .. }
                | ScalarOp::Shrinks(_)
                | ScalarOp::Transition { .. } => true,
                // A loop can build a recursive value that shares its parts.
                // Comparing two of them takes exponential time.
                ScalarOp::Construct(_, args) => args.is_empty() || !repeats,
                ScalarOp::Interpolate(parts) => parts.iter().all(|part| match part {
                    Interpolation::Text(_) => true,
                    Interpolation::Value(id) => matches!(
                        self.slots[*id],
                        Kind::Int(_)
                            | Kind::I64
                            | Kind::U8
                            | Kind::Real
                            | Kind::F32
                            | Kind::Bool
                            | Kind::Unit
                            | Kind::Rune
                            | Kind::String
                    ),
                }),
                ScalarOp::Text(op, _) => matches!(
                    op,
                    TextOp::Encode
                        | TextOp::Decode
                        | TextOp::DecodeLossy
                        | TextOp::Sha256Hex
                        | TextOp::ToRunes
                        | TextOp::FromRunes
                        | TextOp::RuneIds
                        | TextOp::Graphemes
                        | TextOp::Lower
                        | TextOp::Words
                        | TextOp::Trim
                        | TextOp::Normalize
                        | TextOp::ScalarOffsets
                        | TextOp::GraphemeOffsets
                        | TextOp::SliceBytes
                        | TextOp::SplitLiteral
                        | TextOp::JoinLiteral
                        | TextOp::RealFromDecimal
                        | TextOp::Length
                        | TextOp::Index
                        | TextOp::Slice
                        | TextOp::ConcatSeq
                        | TextOp::BadSegmentOffset
                        | TextOp::Stack
                        | TextOp::Filter
                        | TextOp::EqualEach
                        | TextOp::Sort
                        | TextOp::SortBy
                        | TextOp::Reverse
                        | TextOp::Distinct
                        | TextOp::Reduce(_)
                        | TextOp::IsOk
                        | TextOp::GetOr
                        | TextOp::ErrorOffset
                ),
                _ => false,
            };
            if !allowed {
                return Some(format!("it uses {}, which is not tested", step.op.name()));
            }
        }
        None
    }
}

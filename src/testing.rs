//! Native suites. Compilation is separate from case execution.
use crate::{
    ExecutionFailure, FailureClass, Graph, Op, Ty, Value,
    contract::Clause,
    modules::{
        EffectBindings, EffectGrants, IntegrationSuite, NativeSuite, Target, TestCase, TestCaseId,
        TestDeclarationId, VirtualProvider, errors,
    },
};
#[cfg(not(feature = "evaluator"))]
use crate::native_build::{Bench, BenchRefused};
use serde::Serialize;
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    ops::RangeInclusive,
    path::{Path, PathBuf},
};

mod difference;
pub mod examples;
mod missing;
mod mutation;
pub use difference::{DifferingInput, Search};
pub use missing::MissingTests;
pub use mutation::{MutationCounts, MutationReport, MutationResult, MutationSite, MutationStatus};
pub mod coverage;
pub mod plans;
pub(crate) mod property;
pub mod roundtrip;
mod spec;
mod value_property;
pub mod varied;
pub use spec::{CheckedFailures, GuaranteeTrials, SpecReport};

pub(crate) const MAX_NODES: usize = 16_384;
const CASE_FUEL: usize = 1_000_000;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Node {
    Literal(Value),
    PropertyInt,
    Tuple(Vec<usize>),
    Contract { input: usize, clause: Box<Clause> },
    Vector(Vec<usize>),
}

impl Node {
    pub(crate) fn ty(&self, graph: &Graph) -> Ty {
        match self {
            Self::Tuple(_) => Ty::Tuple,
            Self::PropertyInt => Ty::Int,
            Self::Literal(value) => match value {
                Value::Int(_) => Ty::Int,
                Value::Real(_) => Ty::Real,
                Value::Bool(_) => Ty::Bool,
                _ => unreachable!("test scalar literal"),
            },
            Self::Contract { .. } => Ty::Bool,
            Self::Vector(slots) if slots.iter().any(|&slot| graph.ty(slot) == Ty::Real) => {
                Ty::Reals
            }
            Self::Vector(_) => Ty::Vector,
        }
    }

    pub(crate) fn apply(&self, values: &[Value], sized: bool) -> Result<Value, ExecutionFailure> {
        match self {
            Self::Literal(value) => Ok(value.clone()),
            Self::PropertyInt => unreachable!("property inputs are supplied before execution"),
            Self::Tuple(slots) => Ok(Value::Tuple(
                slots.iter().map(|&i| values[i].clone()).collect(),
            )),
            Self::Contract { input, clause } => {
                let input = &values[*input];
                let failure = if clause.output.is_some() {
                    clause.postcondition_failure(input, &values[clause.slot], sized)
                } else {
                    match input {
                        Value::Vector(xs) => clause.precondition_failure(xs),
                        Value::Large(xs) => clause.exact_precondition(xs),
                        _ => unreachable!("checked vector contract"),
                    }
                };
                failure.map_or(Ok(Value::Bool(true)), Err)
            }
            Self::Vector(slots) if slots.iter().any(|&i| matches!(values[i], Value::Real(_))) => {
                Ok(Value::Reals(
                    slots.iter().map(|&i| number(&values[i])).collect(),
                ))
            }
            Self::Vector(slots) => Ok(Value::Vector(
                slots
                    .iter()
                    .map(|&i| {
                        let Value::Int(n) = values[i] else {
                            unreachable!("checked numeric literal")
                        };
                        n
                    })
                    .collect(),
            )),
        }
    }
}

pub(crate) struct Program {
    pub graph: Graph,
    pub steps: Vec<Step>,
    pub coverage_lost: bool,
}

pub(crate) struct Step {
    pub end: usize,
    pub line: usize,
    pub check: Check,
    pub requirement: bool,
    pub coverage_marks: Vec<CoverageMark>,
}

pub(crate) struct CoverageMark {
    pub after_nodes: usize,
    pub line: usize,
    pub function: bool,
}

enum CoverageEvent {
    Run,
    Mark {
        line: usize,
        function: bool,
    },
    Operation {
        line: usize,
        contract: bool,
        failure: Option<FailureClass>,
    },
}

pub(crate) enum Check {
    Bind,
    Assert(usize),
    Compare {
        actual: usize,
        expected: usize,
        op: Comparison,
    },
    Near {
        actual: usize,
        expected: usize,
        absolute: f64,
        relative: f64,
    },
    Failure {
        class: FailureClass,
        origin: Option<RangeInclusive<usize>>,
    },
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Comparison {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Comparison {
    pub(crate) fn parse(token: &str) -> Option<Self> {
        Some(match token {
            "=" | "==" => Self::Eq,
            "!=" | "≠" => Self::Ne,
            "<" => Self::Lt,
            "<=" | "≤" => Self::Le,
            ">" => Self::Gt,
            ">=" | "≥" => Self::Ge,
            _ => return None,
        })
    }
}

pub(crate) fn failure_class(name: &str) -> Option<FailureClass> {
    Some(match name {
        "Arithmetic" => FailureClass::Arithmetic,
        "Bounds" => FailureClass::Bounds,
        "Precondition" => FailureClass::Precondition,
        "Postcondition" => FailureClass::Postcondition,
        "PredicateEvaluation" => FailureClass::PredicateEvaluation,
        _ => return None,
    })
}

#[derive(Clone, Copy, Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Passed,
    Failed,
    Inconclusive,
    Unsupported,
}

#[derive(Serialize)]
pub struct CaseResult {
    pub id: TestCaseId,
    pub status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<ExecutionFailure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trials: Option<TrialCounts>,
}

pub use property::TrialCounts;

#[derive(Serialize)]
pub struct RunBounds {
    pub compiled_nodes_per_case: usize,
    pub operator_fuel_per_execution: usize,
    pub property: PropertyBounds,
}

#[derive(Serialize)]
pub struct PropertyBounds {
    pub generator: &'static str,
    /// Used by properties over text, records and other typed values.
    pub value_generator: &'static str,
    pub seed: u64,
    pub max_length: u32,
    pub valid_trials: u32,
    pub rejection_limit: u32,
    pub value_rejection_limit: u32,
}

#[derive(Serialize)]
pub struct Report {
    pub suite: &'static str,
    pub passed: usize,
    pub failed: usize,
    pub unsupported: usize,
    pub inconclusive: usize,
    pub cases: Vec<CaseResult>,
}

impl NativeSuite {
    pub fn source_snapshot(&self) -> blake3::Hash {
        self.project.source_snapshot()
    }

    pub fn run_bounds(seed: u64) -> RunBounds {
        RunBounds {
            compiled_nodes_per_case: MAX_NODES,
            operator_fuel_per_execution: CASE_FUEL,
            property: property::report_bounds(seed),
        }
    }

    pub fn run(&self) -> Report {
        self.run_seeded(0)
    }

    pub fn run_seeded(&self, seed: u64) -> Report {
        self.run_with_observer(seed, None)
    }

    /// Run a case that the integer-vector graph refused, with the interpreter
    /// that `run` uses. `refusal` says why the graph could not take it.
    fn run_values(&self, case: &TestCase, refusal: String, result: &mut CaseResult) {
        let root = &self.project.workspace.root;
        let compiled = self
            .project
            .compile_values(case, false)
            .map_err(|error| {
                if self.project.needs_values(case) {
                    error
                } else {
                    refusal
                }
            });
        match compiled {
            Err(detail) => {
                result.status = Status::Failed;
                result.detail = Some(relative_message(&detail, root));
            }
            Ok((linked, plan)) => {
                let grants = EffectGrants::default();
                let mut provider = VirtualProvider::default();
                let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
                if let Err(mut failure) = linked.run_integration(plan, &mut bindings) {
                    result.status = Status::Failed;
                    make_failure_relative(&mut failure, root);
                    result.failure = Some(failure);
                }
            }
        }
    }

    fn run_with_observer(
        &self,
        seed: u64,
        mut coverage: Option<&mut coverage::Collector>,
    ) -> Report {
        // Compile every case before running any of them; an invalid case
        // cannot execute partial code and does not suppress independent cases.
        let compiled: Vec<_> = self
            .cases
            .iter()
            .map(|case| {
                let generators = if matches!(case.id.declaration, TestDeclarationId::Property(_)) {
                    Some(property::Generators::from_test(
                        self.project.native_declaration(case),
                    )?)
                } else {
                    None
                };
                Some(
                    self.project
                        .compile_native_with_coverage(case, generators.as_ref(), coverage.is_some())
                        .map(|(linked, program)| (linked, program, generators)),
                )
            })
            .collect();
        let root = &self.project.workspace.root;
        let cases: Vec<_> = self
            .cases
            .iter()
            .zip(compiled)
            .map(|(case, compiled)| {
                let mut result = CaseResult {
                    id: case.id.clone(),
                    status: Status::Passed,
                    detail: None,
                    failure: None,
                    trials: None,
                };
                if let Some(Ok((_, program, _))) = &compiled
                    && program.coverage_lost
                    && let Some(coverage) = &mut coverage
                {
                    coverage.mark_loss();
                }
                match compiled {
                    None => {
                        if let Some(coverage) = &mut coverage {
                            coverage.mark_loss();
                        }
                        self.run_value_property(case, None, seed, &mut result);
                    }
                    Some(Err(detail))
                        if matches!(case.id.declaration, TestDeclarationId::Property(_)) =>
                    {
                        if let Some(coverage) = &mut coverage {
                            coverage.mark_loss();
                        }
                        self.run_value_property(case, Some(detail), seed, &mut result);
                    }
                    Some(Err(detail)) => {
                        if let Some(coverage) = &mut coverage {
                            coverage.mark_loss();
                        }
                        self.run_values(case, detail, &mut result);
                    }
                    Some(Ok((linked, program, Some(generators)))) => {
                        let mut observe = |event| {
                            if let Some(coverage) = &mut coverage {
                                coverage.record(&linked, event);
                            }
                        };
                        property::run_case(
                            &mut result,
                            &linked,
                            &program,
                            &generators,
                            seed,
                            root,
                            &mut observe,
                        );
                    }
                    Some(Ok((linked, program, None))) => {
                        if let Err(RunFailure {
                            line,
                            detail,
                            execution,
                            ..
                        }) = program.run_observed(vec![Value::Vector(Vec::new())], |event| {
                            if let Some(coverage) = &mut coverage {
                                coverage.record(&linked, event);
                            }
                        }) {
                            result.status = Status::Failed;
                            let location = linked
                                .origin(line)
                                .map(|(file, line)| {
                                    format!("{}:{line}: ", relative_path(file, root).display())
                                })
                                .unwrap_or_default();
                            result.detail = Some(format!("{location}{detail}"));
                            result.failure =
                                execution.map(|failure| report_failure(&linked, *failure, root));
                        }
                    }
                }
                result
            })
            .collect();
        Report::new("unit", cases)
    }
}

impl NativeSuite {
    /// The errors in the bodies of tests, properties and benches, each with its
    /// place.
    /// Those that follow from an error in a definition are left out. Other
    /// errors, such as one of a type, show when the tests run.
    pub fn body_errors(&self, broken: &BTreeSet<Target>) -> Vec<String> {
        let project = &self.project;
        let mut places = BTreeSet::new();
        let mut errors = vec![];
        for case in self.unfit() {
            let Some(mut error) = self.body_error(case) else {
                continue;
            };
            let test = project.native_declaration(case);
            let last = test.body.last().unwrap_or(&test.header);
            let lines = test.header.line + 1..=last.line + last.text.split('\n').count();
            let own = errors::place(&error).is_some_and(|(file, line, _)| {
                Path::new(file) == case.file && lines.contains(&line)
            });
            let used = case.references.iter().map(|r| &r.target);
            let mut used = used
                .chain(&case.target)
                .flat_map(|target| project.reachable(target));
            // A wrong type here can follow from an error in a helper. What a
            // reader of the test alone calls wrong does not.
            if !(own && test.suspect(project.language(&case.file)))
                && used.any(|target| broken.contains(&target))
            {
                continue;
            }
            if errors::place(&error).is_none() {
                error = format!(
                    "{}:line {}: {error}",
                    case.file.display(),
                    case.site.line + 1
                );
            }
            let place = errors::place(&error).map(|(file, line, _)| (file.to_owned(), line));
            if places.insert(place) {
                errors.push(error);
            }
        }
        errors
    }

    /// The cases whose bodies may have an error. To compile each body alone
    /// makes `check` up to 20 times slower on a file with hundreds of tests, so
    /// a file's bodies are read as one program. If something in it is wrong,
    /// its halves tell where.
    fn unfit(&self) -> Vec<&TestCase> {
        let project = &self.project;
        let mut unfit = vec![];
        let mut groups = BTreeMap::<_, Vec<_>>::new();
        for (at, case) in self.cases.iter().chain(&self.benches).enumerate() {
            let test = project.native_declaration(case);
            if test.suspect(project.language(&case.file))
                && !matches!(case.id.declaration, TestDeclarationId::Bench(_))
            {
                unfit.push((at, case));
                continue;
            }
            let (alone, column) = match &case.id.declaration {
                // Its inputs belong to the program.
                TestDeclarationId::Property(_) | TestDeclarationId::Bench(_) => (at + 1, 0),
                TestDeclarationId::Table(_) => (0, 2),
                TestDeclarationId::Test(_) => (0, test.body.first().map_or(0, |part| part.start)),
            };
            let group = groups.entry((&case.file, alone, column)).or_default();
            group.push((at, case));
        }
        let mut waiting: Vec<_> = groups.into_values().collect();
        while let Some(mut group) = waiting.pop() {
            let cases: Vec<_> = group.iter().map(|(_, case)| *case).collect();
            if project.bodies_fit(&cases) {
                continue;
            }
            if group.len() == 1 {
                unfit.append(&mut group);
                continue;
            }
            let half = group.split_off(group.len() / 2);
            waiting.extend([half, group]);
        }
        unfit.sort_by_key(|(at, _)| *at);
        unfit.into_iter().map(|(_, case)| case).collect()
    }

    /// Why a body cannot run, as a run would report it. None if it runs, or if
    /// the evaluators do not support it.
    fn body_error(&self, case: &TestCase) -> Option<String> {
        let project = &self.project;
        let refusal = match &case.id.declaration {
            TestDeclarationId::Bench(_) => return project.compile_values(case, false).err(),
            TestDeclarationId::Property(_) => {
                let declaration = project.native_declaration(case);
                match property::Generators::from_test(declaration) {
                    Some(generators) => {
                        Some(project.compile_native(case, Some(&generators)).err()?)
                    }
                    None if value_property::undrawable(declaration).is_some() => return None,
                    None => None,
                }
            }
            _ => Some(project.compile_native(case, None).err()?),
        };
        let error = project.compile_values(case, false).err()?;
        let refusal = refusal.filter(|_| !project.needs_values(case));
        Some(refusal.unwrap_or(error))
    }

    /// A native program that times the last line of a `bench` declaration.
    pub fn bench_program(&self, case: &TestCase) -> Result<crate::composite::CpuArtifact, String> {
        self.project.compile_bench(case)
    }

    /// The same for a native backend, checked and ready to build, or why there
    /// is none. `source` is the package as the user named it.
    #[cfg(not(feature = "evaluator"))]
    pub fn native_bench(
        &self,
        case: &TestCase,
        source: &str,
    ) -> Result<Result<Bench, BenchRefused>, String> {
        self.project.lower_bench(case, source)
    }

    /// The source lines of a benchmark's body.
    pub fn bench_lines(&self, case: &TestCase) -> Vec<String> {
        let body = &self.project.native_declaration(case).body;
        body.iter().map(|line| line.text.clone()).collect()
    }
}

impl IntegrationSuite {
    /// Each case receives a separate virtual filesystem and captured streams.
    /// Fixture contents do not confer read or write authority.
    pub fn run(&self, grants: &EffectGrants, files: &BTreeMap<String, String>) -> Report {
        self.run_with_inputs(grants, files, &[], &BTreeMap::new())
    }

    pub fn run_with_inputs(
        &self,
        grants: &EffectGrants,
        files: &BTreeMap<String, String>,
        args: &[String],
        env: &BTreeMap<String, String>,
    ) -> Report {
        let compiled: Vec<_> = self
            .cases()
            .iter()
            .map(|case| {
                (!matches!(case.id.declaration, TestDeclarationId::Property(_)))
                    .then(|| self.0.project.compile_integration(case))
            })
            .collect();
        let root = &self.0.project.workspace.root;
        let cases = self
            .cases()
            .iter()
            .zip(compiled)
            .map(|(case, compiled)| {
                let mut result = CaseResult {
                    id: case.id.clone(),
                    status: Status::Passed,
                    detail: None,
                    failure: None,
                    trials: None,
                };
                match compiled {
                    None => {
                        result.status = Status::Unsupported;
                        result.detail = Some("integration properties are not supported".into());
                    }
                    Some(Err(detail)) => {
                        result.status = Status::Failed;
                        result.detail = Some(relative_message(&detail, root));
                    }
                    Some(Ok((linked, plan))) => {
                        let mut provider = VirtualProvider::default()
                            .with_args(args.iter().map(std::ffi::OsString::from).collect());
                        for (key, text) in files {
                            provider = provider.with_file(key, text);
                        }
                        for (name, value) in env {
                            provider = provider.with_env(name, value);
                        }
                        // The launcher supplies a ceiling for all three roles;
                        // the linked case also applies reachable package restrictions.
                        let mut bindings =
                            EffectBindings::new(&mut provider, grants, grants, grants);
                        if let Err(mut failure) = linked.run_integration(plan, &mut bindings) {
                            result.status = Status::Failed;
                            make_failure_relative(&mut failure, root);
                            result.failure = Some(failure);
                        }
                    }
                }
                result
            })
            .collect();
        Report::new("integration", cases)
    }
}

impl Report {
    fn new(suite: &'static str, cases: Vec<CaseResult>) -> Self {
        Self {
            suite,
            passed: cases.iter().filter(|c| c.status == Status::Passed).count(),
            failed: cases.iter().filter(|c| c.status == Status::Failed).count(),
            unsupported: cases
                .iter()
                .filter(|c| c.status == Status::Unsupported)
                .count(),
            inconclusive: cases
                .iter()
                .filter(|c| c.status == Status::Inconclusive)
                .count(),
            cases,
        }
    }
}

fn relative_path(path: &Path, root: &Path) -> PathBuf {
    path.strip_prefix(root).unwrap_or(path).to_owned()
}

fn relative_message(message: &str, root: &Path) -> String {
    message.replace(&format!("{}/", root.display()), "")
}

fn report_failure(
    linked: &crate::modules::Linked,
    failure: ExecutionFailure,
    root: &Path,
) -> ExecutionFailure {
    let mut failure = linked.execution_failure(failure);
    make_failure_relative(&mut failure, root);
    failure
}

fn make_failure_relative(failure: &mut ExecutionFailure, root: &Path) {
    for span in [&mut failure.declaration, &mut failure.call]
        .into_iter()
        .flatten()
    {
        if let Some(file) = &span.file {
            span.file = Some(relative_path(file, root));
        }
    }
    failure.message = relative_message(&failure.message, root);
}

struct RunFailure {
    step: usize,
    line: usize,
    detail: String,
    execution: Option<Box<ExecutionFailure>>,
    node: Option<usize>,
    exhausted: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Passed,
    Rejected,
}

impl Program {
    /// Documentation reports carry only a failure category and source line.
    /// Native assertion details can include actual and expected values.
    pub(crate) fn run_doc(&self) -> Result<(), (usize, &'static str)> {
        self.run(vec![Value::Vector(Vec::new())])
            .map(|_| ())
            .map_err(|failure| {
                let kind = if failure.exhausted {
                    "budget"
                } else if failure.execution.is_some() {
                    "checked_failure"
                } else {
                    "assertion"
                };
                (failure.line, kind)
            })
    }

    fn run(&self, values: Vec<Value>) -> Result<Outcome, RunFailure> {
        self.run_observed(values, |_| {})
    }

    fn run_observed(
        &self,
        mut values: Vec<Value>,
        mut observe: impl FnMut(CoverageEvent),
    ) -> Result<Outcome, RunFailure> {
        observe(CoverageEvent::Run);
        let mut remaining = CASE_FUEL;
        for (index, step) in self.steps.iter().enumerate() {
            let failed = |detail, execution: Option<ExecutionFailure>, node| RunFailure {
                step: index,
                line: step.line,
                detail,
                execution: execution.map(Box::new),
                node,
                exhausted: false,
            };
            let exhausted = || RunFailure {
                exhausted: true,
                ..failed(
                    format!("case exhausted its {CASE_FUEL}-unit work budget"),
                    None,
                    None,
                )
            };
            let mut stopped = None;
            let mut marks = step.coverage_marks.iter().peekable();
            loop {
                while let Some(mark) = marks.next_if(|mark| mark.after_nodes < values.len()) {
                    observe(CoverageEvent::Mark {
                        line: mark.line,
                        function: mark.function,
                    });
                }
                if values.len() > step.end {
                    break;
                }
                let node = &self.graph.nodes[values.len() - 1];
                let cost = match &node.op {
                    Op::Test(op) => match op.as_ref() {
                        Node::Tuple(slots) => slots.iter().fold(1usize, |cost, &slot| {
                            cost.saturating_add(value_cost(&values[slot]))
                        }),
                        Node::Vector(slots) => slots.len().max(1),
                        Node::Contract { input, clause } => value_cost(&values[*input])
                            .saturating_add(value_cost(&values[clause.slot])),
                        Node::Literal(_) | Node::PropertyInt => 1,
                    },
                    Op::Binary(_, rhs) => {
                        value_cost(&values[*rhs]).saturating_add(value_cost(&values[node.source]))
                    }
                    Op::Indexed(_) => value_cost(&values[node.source]).saturating_pow(2),
                    Op::Sort | Op::KeysByCount { .. } | Op::SelectRank(_) => {
                        let n = value_cost(&values[node.source]);
                        n.saturating_mul(1 + n.ilog2() as usize)
                    }
                    _ => value_cost(&values[node.source]),
                };
                remaining = remaining.checked_sub(cost).ok_or_else(exhausted)?;
                let outcome = self.graph.execute_node(node, &values, false);
                observe(CoverageEvent::Operation {
                    line: node.line,
                    contract: matches!(&node.op, Op::Test(op) if matches!(**op, Node::Contract { .. })),
                    failure: outcome.as_ref().err().map(|failure| failure.class),
                });
                match outcome {
                    Ok(value) => values.push(value),
                    Err(failure) => {
                        stopped = Some(failure);
                        break;
                    }
                }
            }
            if let Check::Failure { class, origin } = &step.check {
                let Some(failure) = stopped else {
                    return Err(failed(
                        format!("expected {class:?}, but the expression returned"),
                        None,
                        None,
                    ));
                };
                if failure.class != *class {
                    return Err(failed(
                        format!("expected {class:?}, got {:?}", failure.class),
                        Some(failure),
                        Some(values.len()),
                    ));
                }
                if origin.as_ref().is_some_and(|range| {
                    failure
                        .declaration
                        .as_ref()
                        .is_none_or(|span| !range.contains(&span.line))
                }) {
                    return Err(failed(
                        format!("{class:?} came from a different declaration"),
                        Some(failure),
                        Some(values.len()),
                    ));
                }
                // The closure cannot export bindings or memoized calls.
                values.resize(step.end + 1, Value::Bool(false));
                continue;
            }
            if let Some(failure) = stopped {
                return Err(failed(
                    format!("unexpected {:?} failure", failure.class),
                    Some(failure),
                    Some(values.len()),
                ));
            }
            let checked = match step.check {
                Check::Bind => Ok(()),
                Check::Assert(slot) if values[slot] == Value::Bool(true) => Ok(()),
                Check::Assert(_) => Err("assertion was false".into()),
                Check::Compare {
                    actual,
                    expected,
                    op,
                } => {
                    remaining = remaining
                        .checked_sub(
                            value_cost(&values[actual])
                                .saturating_add(value_cost(&values[expected])),
                        )
                        .ok_or_else(exhausted)?;
                    compare(&values[actual], &values[expected], op)
                }
                Check::Near {
                    actual,
                    expected,
                    absolute,
                    relative,
                } => {
                    remaining = remaining
                        .checked_sub(
                            value_cost(&values[actual])
                                .saturating_add(value_cost(&values[expected])),
                        )
                        .ok_or_else(exhausted)?;
                    equal(
                        &values[actual],
                        &values[expected],
                        Some((absolute, relative)),
                    )
                }
                Check::Failure { .. } => unreachable!(),
            };
            if let Err(detail) = checked {
                if step.requirement {
                    return Ok(Outcome::Rejected);
                }
                return Err(failed(detail, None, None));
            }
        }
        Ok(Outcome::Passed)
    }
}

fn value_cost(value: &Value) -> usize {
    match value {
        Value::Tuple(values) => values
            .iter()
            .fold(1usize, |cost, value| cost.saturating_add(value_cost(value))),
        Value::Counts(values) => values.len().max(1),
        Value::Large(values) => values.entries().max(1),
        _ => value.len().unwrap_or(1).max(1),
    }
}

fn number(value: &Value) -> f64 {
    match value {
        Value::Real(n) => *n,
        Value::Int(n) => *n as f64,
        Value::Large(n) => n.real().expect("checked scalar"),
        _ => unreachable!("checked scalar"),
    }
}

/// Compare numbers, or lists of numbers, with a tolerance.
pub(crate) fn near(a: &Value, b: &Value, absolute: f64, relative: f64) -> Result<(), String> {
    equal(a, b, Some((absolute, relative)))
}

fn numeric_order(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Large(_), _) | (_, Value::Large(_)) => {
            crate::large::order(a, b).expect("checked numbers")
        }
        (Value::Int(x), Value::Int(y)) => x.cmp(y),
        (Value::Int(x), Value::Real(y)) => {
            // Compare the integral part before considering a fractional tail.
            let integer = y.trunc() as i128;
            i128::from(*x).cmp(&integer).then_with(|| {
                if y.fract() > 0.0 {
                    Ordering::Less
                } else if y.fract() < 0.0 {
                    Ordering::Greater
                } else {
                    Ordering::Equal
                }
            })
        }
        (Value::Real(_), Value::Int(_)) => numeric_order(b, a).reverse(),
        _ => number(a).partial_cmp(&number(b)).expect("finite real"),
    }
}

fn compare(a: &Value, b: &Value, op: Comparison) -> Result<(), String> {
    match op {
        Comparison::Eq => equal(a, b, None),
        Comparison::Ne if equal(a, b, None).is_err() => Ok(()),
        Comparison::Ne => Err("expected unequal values".into()),
        ordered => {
            let order = numeric_order(a, b);
            if matches!(
                (ordered, order),
                (Comparison::Lt | Comparison::Le, Ordering::Less)
                    | (Comparison::Le | Comparison::Ge, Ordering::Equal)
                    | (Comparison::Gt | Comparison::Ge, Ordering::Greater)
            ) {
                Ok(())
            } else {
                Err(format!(
                    "ordered assertion was false: actual {a}, expected against {b}"
                ))
            }
        }
    }
}

fn equal(a: &Value, b: &Value, tolerance: Option<(f64, f64)>) -> Result<(), String> {
    let mut worst = None;
    differences(a, b, tolerance, &mut Vec::new(), &mut worst);
    if let Some((_, index, actual, expected)) = worst {
        let at = if index.is_empty() {
            String::new()
        } else {
            format!(" at index {index:?}")
        };
        Err(format!(
            "values differ{at}: actual {actual}, expected {expected}"
        ))
    } else {
        Ok(())
    }
}

fn is_number(value: &Value) -> bool {
    match value {
        Value::Int(_) | Value::Real(_) => true,
        Value::Large(value) => value.is_int(),
        _ => false,
    }
}

/// The items of a list of numbers.
fn items(value: &Value) -> Vec<Value> {
    match value {
        Value::Vector(xs) => xs.iter().copied().map(Value::Int).collect(),
        Value::Reals(xs) => xs.iter().copied().map(Value::Real).collect(),
        Value::Large(xs) => xs.items(),
        _ => vec![],
    }
}

type Difference = (f64, Vec<usize>, String, String);

fn differences(
    a: &Value,
    b: &Value,
    tolerance: Option<(f64, f64)>,
    index: &mut Vec<usize>,
    worst: &mut Option<Difference>,
) {
    let mut item = |i, a: &Value, b: &Value| {
        index.push(i);
        differences(a, b, tolerance, index, worst);
        index.pop();
    };
    match (a, b) {
        (Value::Tuple(a), Value::Tuple(b)) if a.len() == b.len() => {
            for (i, (a, b)) in a.iter().zip(b.iter()).enumerate() {
                item(i, a, b);
            }
            return;
        }
        (Value::Vector(a), Value::Vector(b)) if a.len() == b.len() => {
            for (i, (&a, &b)) in a.iter().zip(b).enumerate() {
                item(i, &Value::Int(a), &Value::Int(b));
            }
            return;
        }
        (Value::Vector(a), Value::Reals(b)) if a.len() == b.len() => {
            for (i, (&a, &b)) in a.iter().zip(b).enumerate() {
                item(i, &Value::Int(a), &Value::Real(b));
            }
            return;
        }
        (Value::Reals(a), Value::Vector(b)) if a.len() == b.len() => {
            for (i, (&a, &b)) in a.iter().zip(b).enumerate() {
                item(i, &Value::Real(a), &Value::Int(b));
            }
            return;
        }
        (Value::Large(x), _) | (_, Value::Large(x))
            if !x.is_int() && a.len().is_some() && a.len() == b.len() =>
        {
            for (i, (a, b)) in items(a).iter().zip(&items(b)).enumerate() {
                item(i, a, b);
            }
            return;
        }
        (Value::Reals(a), Value::Reals(b)) if a.len() == b.len() => {
            for (i, (&a, &b)) in a.iter().zip(b).enumerate() {
                item(i, &Value::Real(a), &Value::Real(b));
            }
            return;
        }
        _ => {}
    }
    let error = match (a, b) {
        _ if is_number(a) && is_number(b) => {
            if numeric_order(a, b) == Ordering::Equal {
                return;
            }
            let error = absolute_error(a, b);
            if let Some((abs, rel)) = tolerance {
                let (a, b) = (number(a), number(b));
                let scale = a.abs().max(b.abs());
                let relative = if error.is_finite() {
                    error / scale
                } else {
                    (a / scale - b / scale).abs()
                };
                if error <= abs || relative <= rel {
                    return;
                }
            }
            error
        }
        _ if a == b => return,
        _ => f64::INFINITY,
    };
    if worst.as_ref().is_none_or(|(w, ..)| error > *w) {
        *worst = Some((error, index.clone(), a.to_string(), b.to_string()));
    }
}

fn absolute_error(a: &Value, b: &Value) -> f64 {
    match (a, b) {
        (Value::Int(a), Value::Int(b)) => a.abs_diff(*b) as f64,
        (Value::Int(a), Value::Real(b)) | (Value::Real(b), Value::Int(a))
            if b.abs() <= u64::MAX as f64 =>
        {
            // Subtract the integral components before converting. Near an
            // i64 limit, both full operands can round to the same f64.
            ((i128::from(*a) - b.trunc() as i128) as f64 - b.fract()).abs()
        }
        _ => (number(a) - number(b)).abs(),
    }
}

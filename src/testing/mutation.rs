//! Mutation runs use the pure interpreters and never load proof receipts.
use super::{
    Node, Program, RunFailure,
    difference::{Entries, Search},
    property::BOUNDS,
    relative_message, relative_path,
    value_property::{REJECTION_LIMIT, is_rejected},
};
use crate::{
    Binary, Computation, FailureClass, Op, Ty, Value,
    composite::scalars::{Plan, Scalar, mutate::Operator, shown},
    modules::{Linked, NativeSuite, TestCase, TestCaseId, TestDeclarationId},
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MutationStatus {
    Killed,
    Surviving,
    ProvedEquivalent,
    Invalid,
    TimedOut,
}

impl MutationStatus {
    pub fn name(self) -> &'static str {
        match self {
            Self::Killed => "killed",
            Self::Surviving => "surviving",
            Self::ProvedEquivalent => "proved_equivalent",
            Self::Invalid => "invalid",
            Self::TimedOut => "timed_out",
        }
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct MutationSite {
    pub file: PathBuf,
    pub line: usize,
    pub start: usize,
    pub end: usize,
}

#[derive(Serialize)]
pub struct MutationResult {
    pub site: MutationSite,
    pub original: &'static str,
    pub replacement: &'static str,
    /// The operators as written in source.
    #[serde(skip)]
    pub(super) old_symbol: &'static str,
    #[serde(skip)]
    pub(super) new_symbol: &'static str,
    pub affected_cases: usize,
    pub status: MutationStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub case: Option<TestCaseId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The search for an input that shows what the change does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search: Option<Search>,
}

#[derive(Default, Serialize)]
pub struct MutationCounts {
    pub killed: usize,
    pub surviving: usize,
    pub proved_equivalent: usize,
    pub invalid: usize,
    pub timed_out: usize,
}

#[derive(Serialize)]
pub struct MutationReport {
    pub suite: &'static str,
    pub source_snapshot: String,
    pub baseline_cases: usize,
    pub excluded_properties: usize,
    pub operator_fuel_per_execution: usize,
    pub counts: MutationCounts,
    /// Reached functions that are called and not expanded: those that call
    /// themselves, and helpers of very large programs. They are never changed.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub unchanged: BTreeSet<String>,
    pub mutants: Vec<MutationResult>,
}

/// Work allowed for one run of a test in the interpreter. A test that needs
/// more without any change gets the second budget.
const VALUE_FUEL: [usize; 2] = [super::CASE_FUEL, 100 * super::CASE_FUEL];

/// A passing test compiled for the interpreter that `run` uses.
struct ValueTest {
    linked: Linked,
    plan: Plan,
    /// The drawn inputs of a property, or one empty list. Keeps the inputs
    /// that `requires` rejects, since a change can let them through.
    inputs: Vec<Vec<Scalar>>,
    fuel: usize,
}

struct ValueFailure {
    exhausted: bool,
    detail: String,
}

struct Candidate {
    original: Operator,
    // One source operator can be inlined multiple times into a single case.
    /// Nodes of cases that the integer-vector graph runs.
    native: BTreeMap<usize, Vec<usize>>,
    /// Steps of cases that the value interpreter runs.
    values: BTreeMap<usize, Vec<usize>>,
}

impl Candidate {
    fn new(original: Operator) -> Self {
        Self {
            original,
            native: BTreeMap::new(),
            values: BTreeMap::new(),
        }
    }
}

impl NativeSuite {
    /// Rebuild and run cases against one typed operator change at a time.
    pub fn run_mutations(&self) -> Result<MutationReport, String> {
        self.mutations(true)
    }

    /// As `run_mutations`, with or without the search for missing tests.
    pub(super) fn mutations(&self, search: bool) -> Result<MutationReport, String> {
        let root = &self.project.workspace.root;
        let mut sites = BTreeMap::new();
        let mut baseline_cases = 0;
        let mut unchanged = BTreeSet::new();
        let mut value_tests = BTreeMap::new();
        for (case_index, case) in self.cases.iter().enumerate() {
            let property = matches!(case.id.declaration, TestDeclarationId::Property(_));
            let baseline = |detail: String| {
                Err(format!(
                    "mutation baseline: {}",
                    relative_message(&detail, root)
                ))
            };
            let native = if property {
                None
            } else {
                self.project.compile_native(case, None).ok()
            };
            if let Some((linked, program)) = &native {
                run_case(program).map_err(|failure| {
                    format!(
                        "mutation baseline: {:?} {}",
                        case.id,
                        failure_detail(linked, &failure, root)
                    )
                })?;
                for (node_index, node) in program.graph.nodes.iter().enumerate() {
                    let Op::Binary(original, _) = node.op else {
                        continue;
                    };
                    let Some(site) = node
                        .operation_span
                        .as_ref()
                        .filter(|_| node.call_span.is_some())
                        .and_then(|span| self.mutation_site(linked, span))
                    else {
                        continue;
                    };
                    let original = Operator::from(original);
                    let candidate = sites
                        .entry(site)
                        .or_insert_with(|| Candidate::new(original));
                    debug_assert_eq!(candidate.original, original);
                    candidate
                        .native
                        .entry(case_index)
                        .or_default()
                        .push(node_index);
                }
            }
            // The integer-vector graph changes arithmetic only. Comparisons in
            // the same cases are changed in the interpreter, where it can run
            // them, so that a site counts every test that reaches it.
            let test = match self.value_test(case, property) {
                Ok(Some(test)) => test,
                Ok(None) if native.is_some() => {
                    baseline_cases += 1;
                    continue;
                }
                Ok(None) => continue,
                Err(_) if native.is_some() => {
                    baseline_cases += 1;
                    continue;
                }
                Err(detail) => return baseline(detail),
            };
            baseline_cases += 1;
            unchanged.extend(test.plan.recursive_functions().map(str::to_owned));
            for (step, original, span) in test.plan.operators(false) {
                if original.arithmetic() && native.is_some() {
                    continue;
                }
                let Some(site) = self.mutation_site(&test.linked, span) else {
                    continue;
                };
                let candidate = sites
                    .entry(site)
                    .or_insert_with(|| Candidate::new(original));
                debug_assert_eq!(candidate.original, original);
                candidate.values.entry(case_index).or_default().push(step);
            }
            value_tests.insert(case_index, test);
        }
        if baseline_cases == 0 {
            return Err("mutation testing requires at least one unit case, table row or property over typed values".into());
        }

        let mut entries = None;
        let mutants: Vec<_> = sites
            .into_iter()
            .map(|(site, candidate)| {
                let original = candidate.original;
                let mut result = self.run_mutant(site, candidate, &mut value_tests);
                if search && result.status == MutationStatus::Surviving {
                    let replacement = original.replacement().expect("replaceable operator");
                    result.search = Some(
                        entries
                            .get_or_insert_with(|| Entries::new(self))
                            .search(&result.site, replacement),
                    );
                }
                result
            })
            .collect();
        let mut counts = MutationCounts::default();
        for mutant in &mutants {
            match mutant.status {
                MutationStatus::Killed => counts.killed += 1,
                MutationStatus::Surviving => counts.surviving += 1,
                MutationStatus::ProvedEquivalent => counts.proved_equivalent += 1,
                MutationStatus::Invalid => counts.invalid += 1,
                MutationStatus::TimedOut => counts.timed_out += 1,
            }
        }
        Ok(MutationReport {
            suite: "mutation",
            source_snapshot: self.source_snapshot().to_hex().to_string(),
            baseline_cases,
            excluded_properties: self.cases.len() - baseline_cases,
            operator_fuel_per_execution: super::CASE_FUEL,
            counts,
            unchanged,
            mutants,
        })
    }

    /// Where an operator is written, if this package owns it. Leaves out
    /// operators written in a test, such as in a lambda it passes.
    pub(super) fn mutation_site(
        &self,
        linked: &Linked,
        span: &crate::SourceSpan,
    ) -> Option<MutationSite> {
        let root = &self.project.workspace.root;
        let package = &self.project.workspace.packages[root];
        let span = linked.observation_span(span)?;
        let file = span.file.filter(|file| {
            let source = &self.project.files[file];
            file.starts_with(&package.source)
                && source.package_root == *root
                && !source.module.tests.iter().any(|test| {
                    let body = test
                        .body
                        .iter()
                        .chain(test.rows.iter().map(|row| &row.expected));
                    // Fragments count lines from zero.
                    let last = body.map(|part| part.line).max().unwrap_or(test.header.line);
                    (test.header.line..=last).contains(&(span.line - 1))
                })
        })?;
        Some(MutationSite {
            file: relative_path(&file, root),
            line: span.line,
            start: span.start,
            end: span.end,
        })
    }

    /// Compile and run a case in the value interpreter. None if it cannot
    /// draw the inputs of a property.
    fn value_test(&self, case: &TestCase, property: bool) -> Result<Option<ValueTest>, String> {
        let compiled = self.project.compile_values(case, false);
        let (linked, plan) = match compiled {
            Ok(compiled) => compiled,
            // The integer-vector runner takes this property.
            Err(_) if property && !self.project.needs_values(case) => return Ok(None),
            Err(detail) => return Err(detail),
        };
        let inputs = if property {
            let types = linked.linked_types.as_ref().expect("linked scalar types");
            let Ok(domain) = plan.domain(types) else {
                return Ok(None);
            };
            let mut inputs = vec![];
            let mut valid = 0;
            for draw in 0..BOUNDS.valid_trials + REJECTION_LIMIT {
                if valid == BOUNDS.valid_trials {
                    break;
                }
                let drawn = domain.draw(0, draw);
                let outcome = plan.run_machine::<false>(&drawn, |_| {});
                valid += u32::from(!outcome.is_err_and(|failure| is_rejected(&failure)));
                inputs.push(drawn);
            }
            inputs
        } else {
            vec![vec![]]
        };
        let mut test = ValueTest {
            linked,
            plan,
            inputs,
            fuel: VALUE_FUEL[0],
        };
        let mut outcome = self.run_value_test(case, &test);
        if outcome.as_ref().is_err_and(|failure| failure.exhausted) {
            test.fuel = VALUE_FUEL[1];
            outcome = self.run_value_test(case, &test);
        }
        outcome
            .map(|()| Some(test))
            .map_err(|failure| format!("{:?} {}", case.id, failure.detail))
    }

    fn run_value_test(&self, case: &TestCase, test: &ValueTest) -> Result<(), ValueFailure> {
        let mut stopped = None;
        let mut rejections = 0;
        for inputs in &test.inputs {
            let Err(failure) = test.plan.run_budgeted(inputs, test.fuel) else {
                continue;
            };
            if is_rejected(&failure) {
                rejections += 1;
                continue;
            }
            let exhausted = failure.class == FailureClass::ResourceLimit;
            let failure = test.linked.execution_failure(failure);
            let mut detail = if exhausted {
                format!("case exhausted its {}-unit work budget", test.fuel)
            } else {
                failure.message.clone()
            };
            if !inputs.is_empty() {
                let generators = &self.project.native_declaration(case).generators;
                let drawn: Vec<_> = generators
                    .iter()
                    .zip(inputs)
                    .map(|(generator, value)| format!("{} = {}", generator.name.text, shown(value)))
                    .collect();
                detail = format!("{detail}; fails for {}", drawn.join(", "));
            }
            let site = failure.call.as_deref().or(failure.declaration.as_deref());
            let root = &self.project.workspace.root;
            if let Some((file, line)) = site.and_then(|span| Some((span.file.as_ref()?, span.line)))
            {
                detail = format!("{}:{line}: {detail}", relative_path(file, root).display());
            }
            // A later input can still show a wrong result.
            let failure = ValueFailure { exhausted, detail };
            if !exhausted {
                return Err(failure);
            }
            stopped.get_or_insert(failure);
        }
        if rejections == test.inputs.len() {
            return Err(ValueFailure {
                exhausted: false,
                detail: "requires rejects every input".into(),
            });
        }
        stopped.map_or(Ok(()), Err)
    }

    fn run_mutant(
        &self,
        site: MutationSite,
        candidate: Candidate,
        value_tests: &mut BTreeMap<usize, ValueTest>,
    ) -> MutationResult {
        use MutationStatus::*;
        let Candidate {
            original,
            native,
            values,
        } = candidate;
        let replacement = original.replacement().expect("replaceable operator");
        let mut result = MutationResult {
            site,
            original: original.name(),
            replacement: replacement.name(),
            old_symbol: original.symbol(),
            new_symbol: replacement.symbol(),
            affected_cases: native.len() + values.len(),
            status: Surviving,
            case: None,
            detail: None,
            search: None,
        };
        let root = &self.project.workspace.root;
        let mut proved = true;
        let mut build = Vec::with_capacity(native.len());
        for (index, nodes) in native {
            let case = &self.cases[index];
            let compiled =
                self.project
                    .compile_native(case, None)
                    .and_then(|(linked, mut program)| {
                        proved &= replace(&mut program, &nodes)?;
                        Ok((linked, program))
                    });
            match compiled {
                Ok((linked, program)) => build.push((case, linked, program)),
                Err(detail) => {
                    result.status = Invalid;
                    result.case = Some(case.id.clone());
                    result.detail = Some(relative_message(&detail, root));
                    return result;
                }
            }
        }
        // Returns whether to stop. A later decisive failure supersedes a
        // timeout, but the first one is enough to kill the mutant.
        let record = |result: &mut MutationResult, case: &TestCase, exhausted, detail| {
            let status = if exhausted { TimedOut } else { Killed };
            if result.status == Surviving || status == Killed {
                result.status = status;
                result.case = Some(case.id.clone());
                result.detail = Some(detail);
            }
            status == Killed
        };
        for (case, linked, program) in build {
            if let Err(failure) = run_case(&program) {
                let detail = failure_detail(&linked, &failure, root);
                if record(&mut result, case, failure.exhausted, detail) {
                    return result;
                }
            }
        }
        for (index, steps) in values {
            let case = &self.cases[index];
            let test = value_tests.get_mut(&index).expect("compiled value test");
            proved &= test.plan.adds_zero(&steps);
            if let Err(detail) = test.plan.replace_operators(&steps, replacement) {
                result.status = Invalid;
                result.case = Some(case.id.clone());
                result.detail = Some(detail);
                return result;
            }
            let outcome = self.run_value_test(case, test);
            test.plan
                .replace_operators(&steps, original)
                .expect("the original operator fits");
            if let Err(failure) = outcome
                && record(&mut result, case, failure.exhausted, failure.detail)
            {
                return result;
            }
        }
        if result.status == Surviving && proved {
            result.status = ProvedEquivalent;
            result.detail = Some("integer addition and subtraction of scalar zero both return the left operand without failure".into());
        }
        result
    }
}

fn replace(program: &mut Program, nodes: &[usize]) -> Result<bool, String> {
    let graph = &mut program.graph;
    let mut proved = true;
    for &index in nodes {
        let Some(node) = graph.nodes.get(index) else {
            return Err("operator missing from rebuilt case".into());
        };
        let Op::Binary(original, rhs) = node.op else {
            return Err("operator missing from rebuilt case".into());
        };
        let replacement = match original {
            Binary::Add => Binary::Sub,
            Binary::Sub | Binary::Mul => Binary::Add,
            Binary::Div => Binary::Mul,
        };
        let ty = replacement.output(graph.ty(node.source), graph.ty(rhs))?;
        if ty != node.ty {
            return Err(format!(
                "replacement changes the typed output from {:?} to {ty:?}",
                node.ty
            ));
        }
        proved &= matches!(original, Binary::Add | Binary::Sub)
            && matches!(ty, Ty::Int | Ty::Vector)
            && rhs.checked_sub(1).is_some_and(|rhs| {
                matches!(
                    &graph.nodes[rhs].op,
                    Op::Test(node) if matches!(**node, Node::Literal(Value::Int(0)))
                )
            });
        let computation = Arc::new(Computation {
            ty,
            op: Op::Binary(replacement, rhs),
            source: node.source,
        });
        graph.nodes[index].computation = computation;
    }
    Ok(proved)
}

fn run_case(program: &Program) -> Result<(), RunFailure> {
    program.run(vec![Value::Vector(Vec::new())]).map(|_| ())
}

fn failure_detail(linked: &Linked, failure: &RunFailure, root: &Path) -> String {
    let detail = relative_message(&failure.detail, root);
    linked.origin(failure.line).map_or_else(
        || detail.clone(),
        |(file, line)| format!("{}:{line}: {detail}", relative_path(file, root).display()),
    )
}

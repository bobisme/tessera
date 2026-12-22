//! Mutation builds use the pure native interpreter and never load proof receipts.
use super::{Node, Program, RunFailure, relative_message, relative_path};
use crate::{
    Binary, Computation, Op, Ty, Value,
    modules::{Linked, NativeSuite, TestCaseId, TestDeclarationId},
};
use serde::Serialize;
use std::{
    collections::BTreeMap,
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
    pub affected_cases: usize,
    pub status: MutationStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub case: Option<TestCaseId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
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
    /// Cases over text, variants or typed helpers, which have no mutable graph.
    pub excluded_values: usize,
    pub operator_fuel_per_execution: usize,
    pub counts: MutationCounts,
    pub mutants: Vec<MutationResult>,
}

struct Candidate {
    original: Binary,
    // One source operator can be inlined multiple times into a single case.
    uses: BTreeMap<usize, Vec<usize>>,
}

impl NativeSuite {
    /// Rebuild and run unit/table cases against one typed operator change at a time.
    pub fn run_mutations(&self) -> Result<MutationReport, String> {
        let root = &self.project.workspace.root;
        let package = &self.project.workspace.packages[root];
        let mut sites = BTreeMap::new();
        let mut baseline_cases = 0;
        let mut excluded_values = 0;
        for (case_index, case) in self.cases.iter().enumerate() {
            if matches!(case.id.declaration, TestDeclarationId::Property(_)) {
                continue;
            }
            let (linked, program) = match self.project.compile_native(case, None) {
                Ok(compiled) => compiled,
                Err(_) if self.project.compile_values(case, false).is_ok() => {
                    excluded_values += 1;
                    continue;
                }
                Err(detail) => {
                    return Err(format!(
                        "mutation baseline: {}",
                        relative_message(&detail, root)
                    ));
                }
            };
            run_case(&program).map_err(|failure| {
                format!(
                    "mutation baseline: {:?} {}",
                    case.id,
                    failure_detail(&linked, &failure, root)
                )
            })?;
            baseline_cases += 1;
            for (node_index, node) in program.graph.nodes.iter().enumerate() {
                let Op::Binary(original, _) = node.op else {
                    continue;
                };
                let Some(span) = node
                    .operation_span
                    .as_ref()
                    .filter(|_| node.call_span.is_some())
                    .and_then(|span| linked.observation_span(span))
                else {
                    continue;
                };
                let Some(file) = span.file.filter(|file| {
                    file.starts_with(&package.source)
                        && self.project.files[file].package_root == *root
                }) else {
                    continue;
                };
                let site = MutationSite {
                    file: relative_path(&file, root),
                    line: span.line,
                    start: span.start,
                    end: span.end,
                };
                let candidate = sites.entry(site).or_insert_with(|| Candidate {
                    original,
                    uses: BTreeMap::new(),
                });
                debug_assert_eq!(candidate.original, original);
                candidate
                    .uses
                    .entry(case_index)
                    .or_default()
                    .push(node_index);
            }
        }
        if baseline_cases == 0 {
            return Err("mutation testing requires at least one unit or table case".into());
        }

        let mutants: Vec<_> = sites
            .into_iter()
            .map(|(site, candidate)| self.run_mutant(site, candidate))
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
            excluded_properties: self.cases.len() - baseline_cases - excluded_values,
            excluded_values,
            operator_fuel_per_execution: super::CASE_FUEL,
            counts,
            mutants,
        })
    }

    fn run_mutant(&self, site: MutationSite, candidate: Candidate) -> MutationResult {
        use MutationStatus::*;
        let original = candidate.original;
        let replacement = match original {
            Binary::Add => Binary::Sub,
            Binary::Sub | Binary::Mul => Binary::Add,
            Binary::Div => Binary::Mul,
        };
        let mut result = MutationResult {
            site,
            original: original.operation(),
            replacement: replacement.operation(),
            affected_cases: candidate.uses.len(),
            status: Surviving,
            case: None,
            detail: None,
        };
        let root = &self.project.workspace.root;
        let mut proved = true;
        let mut build = Vec::with_capacity(candidate.uses.len());
        for (index, nodes) in candidate.uses {
            let case = &self.cases[index];
            let compiled =
                self.project
                    .compile_native(case, None)
                    .and_then(|(linked, mut program)| {
                        proved &= replace(&mut program, &nodes, original, replacement)?;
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
        for (case, linked, program) in build {
            if let Err(failure) = run_case(&program) {
                let status = if failure.exhausted { TimedOut } else { Killed };
                // A later decisive failure supersedes a timeout, but the
                // first decisive failure is enough to kill the mutant.
                if result.status == Surviving || status == Killed {
                    result.status = status;
                    result.case = Some(case.id.clone());
                    result.detail = Some(failure_detail(&linked, &failure, root));
                }
                if status == Killed {
                    return result;
                }
            }
        }
        if result.status == Surviving && proved {
            result.status = ProvedEquivalent;
            result.detail = Some("integer addition and subtraction of scalar zero both return the left operand without failure".into());
        }
        result
    }
}

fn replace(
    program: &mut Program,
    nodes: &[usize],
    original: Binary,
    replacement: Binary,
) -> Result<bool, String> {
    let graph = &mut program.graph;
    let mut proved = true;
    for &index in nodes {
        let Some(node) = graph.nodes.get(index) else {
            return Err("operator missing from rebuilt case".into());
        };
        let Op::Binary(op, rhs) = node.op else {
            return Err("operator missing from rebuilt case".into());
        };
        if op != original {
            return Err("operator changed in rebuilt case".into());
        }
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

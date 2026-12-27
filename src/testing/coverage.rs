//! Source coverage for the isolated CPU native test graph.
#[cfg(not(feature = "evaluator"))]
mod diff;

use super::{CoverageEvent, Report as TestReport, RunBounds, Status, relative_path};
use crate::{
    FailureClass,
    modules::{Definition, Linked, Module, NativeSuite, Project, TestCaseId},
    observe::events::Count,
    source::{self, Kind as TokenKind},
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

const UNAVAILABLE: &[&str] = &[
    "Independent expression, branch and Boolean outcome coverage",
    "Array, generated/native, device and provider-backed targets",
    "Dependency and standard library sites, doc and spec suites, and simulations",
    "Separate contract skip and vacuity categories",
];
pub(crate) const MARKS_PER_CASE: usize = 4 * super::MAX_NODES;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Ord, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Function,
    Line,
    Requires,
    Ensures,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Match {
    Exact,
    Structural,
    Candidate,
    Ambiguous,
    Unmatched,
    Unavailable,
}

#[derive(Debug, Serialize)]
pub struct BaselineMatch {
    pub status: Match,
    pub lines: Vec<usize>,
    pub changed: bool,
    pub reason: &'static str,
}

#[derive(Debug, Serialize)]
pub struct Site {
    pub file: PathBuf,
    pub definition: String,
    pub kind: Kind,
    /// One-based position in the original snapshot, at line precision.
    pub line: usize,
    pub ordinal: usize,
    pub exclusion: Option<&'static str>,
    pub hits: Option<Count>,
    pub checked_failures: BTreeMap<FailureClass, Count>,
    pub baseline: Option<BaselineMatch>,
}

impl Site {
    pub fn selected(&self) -> bool {
        self.baseline.as_ref().is_none_or(|base| base.changed)
    }
}

#[derive(Debug, Serialize)]
pub struct Baseline {
    pub commit: String,
    pub removed: Vec<OldSite>,
    pub unavailable_files: Vec<PathBuf>,
}

#[derive(Debug, Serialize)]
pub struct OldSite {
    pub file: PathBuf,
    pub definition: String,
    pub line: usize,
    pub kind: Kind,
}

#[derive(Default, Debug, Serialize)]
pub struct Totals {
    pub raw: usize,
    pub eligible: usize,
    pub reached: usize,
}

#[derive(Debug, Serialize)]
pub struct Summary {
    pub functions: Totals,
    pub lines: Totals,
    pub requires: Totals,
    pub ensures: Totals,
}

#[derive(Serialize)]
pub struct TestTotals {
    pub passed: usize,
    pub failed: usize,
    pub unsupported: usize,
    pub inconclusive: usize,
    pub cases: Vec<TestCase>,
}

#[derive(Serialize)]
pub struct TestCase {
    pub id: TestCaseId,
    pub status: Status,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GateStatus {
    Passed,
    BelowThreshold,
    NotApplicable,
    MissingEvidence,
}

#[derive(Debug, Serialize)]
pub struct Gate {
    pub minimum_basis_points: u16,
    pub status: GateStatus,
}

#[derive(Serialize)]
pub struct Report {
    pub schema: &'static str,
    pub target: &'static str,
    pub source_snapshot: String,
    pub runtime_build: &'static str,
    pub bounds: RunBounds,
    pub source_mark_limit_per_case: usize,
    pub tests: TestTotals,
    pub executions: Count,
    pub lower_bound: bool,
    pub complete: bool,
    pub baseline: Option<Baseline>,
    pub summary: Summary,
    pub sites: Vec<Site>,
    pub unavailable: &'static [&'static str],
    pub lcov_omits: &'static str,
    pub gate: Option<Gate>,
}

impl Report {
    pub fn apply_threshold(&mut self, minimum_basis_points: u16) {
        let lines = &self.summary.lines;
        let status = if !self.complete {
            GateStatus::MissingEvidence
        } else if lines.eligible == 0 {
            GateStatus::NotApplicable
        } else if lines.reached as u128 * 10_000
            >= lines.eligible as u128 * u128::from(minimum_basis_points)
        {
            GateStatus::Passed
        } else {
            GateStatus::BelowThreshold
        };
        self.gate = Some(Gate {
            minimum_basis_points,
            status,
        });
    }

    pub fn failed(&self) -> bool {
        self.tests.failed != 0
            || self.tests.inconclusive != 0
            || self.gate.as_ref().is_some_and(|gate| {
                matches!(
                    gate.status,
                    GateStatus::BelowThreshold | GateStatus::MissingEvidence
                )
            })
    }
}

#[cfg(not(feature = "evaluator"))]
pub fn run(path: &Path, seed: u64, base: Option<&str>) -> Result<Report, String> {
    let suite = Project::discover_tests(path)?;
    let mut collector = Collector::new(&suite.project);
    let baseline = base
        .map(|revision| diff::compare(&suite.project, &mut collector.sites, revision))
        .transpose()?;
    let tests = suite.run_with_observer(seed, Some(&mut collector));
    Ok(collector.finish(&suite, seed, tests, baseline))
}

#[derive(Eq, PartialEq)]
struct Row {
    line: usize,
    kind: Kind,
    tokens: Vec<String>,
}

fn spelling(text: &str) -> Vec<String> {
    source::scan(text)
        .tokens
        .into_iter()
        .filter(|token| !matches!(token.kind, TokenKind::Comment | TokenKind::Doc))
        .map(|token| text[token.span].to_owned())
        .collect()
}

fn rows(definition: &Definition) -> Vec<Row> {
    let mut rows = vec![Row {
        line: definition.name.line + 1,
        kind: Kind::Function,
        tokens: vec![definition.name.text.clone()],
    }];
    let mut body: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for fragment in &definition.body {
        for (offset, line) in fragment.text.lines().enumerate() {
            body.entry(fragment.line + offset + 1)
                .or_default()
                .extend(spelling(line));
        }
    }
    rows.extend(body.into_iter().filter_map(|(line, tokens)| {
        tokens
            .iter()
            .any(|token| !matches!(token.as_str(), ")" | "]" | "⟩" | "," | "∥"))
            .then_some(Row {
                line,
                kind: Kind::Line,
                tokens,
            })
    }));
    rows.extend(definition.clauses.iter().map(|clause| {
        let tokens = spelling(&clause.text);
        let kind = if tokens.first().is_some_and(|token| token == "requires") {
            Kind::Requires
        } else {
            Kind::Ensures
        };
        Row {
            line: clause.line + 1,
            kind,
            tokens,
        }
    }));
    rows.sort_by_key(|row| (row.line, row.kind));
    rows
}

fn exclusion(
    definition: &Definition,
    effects: &crate::modules::EffectSummary,
) -> Option<&'static str> {
    if definition.type_alias.is_some() {
        Some("type alias has no runtime body")
    } else if definition.is_hole() {
        Some("definition has no implementation")
    } else if !effects.inferred.is_empty() {
        Some("inferred effects require a provider-backed target")
    } else if !definition.signature.is_empty()
        && !matches!(definition.vector_signature(), Ok(Some(_)))
    {
        Some("signature is unavailable on the native test graph")
    } else {
        None
    }
}

type Locations = BTreeMap<PathBuf, BTreeMap<(usize, Kind), usize>>;

pub(super) struct Collector {
    sites: Vec<Site>,
    locations: Locations,
    executions: Count,
    lost_marks: bool,
    lines_this_run: BTreeSet<usize>,
}

impl Collector {
    fn new(project: &Project) -> Self {
        let mut sites = Vec::new();
        let mut locations = Locations::new();
        for (path, module) in &project.files {
            if module.package_root != project.workspace.root {
                continue;
            }
            let file = relative_path(path, &project.workspace.root);
            let index = locations.entry(path.clone()).or_default();
            for def in &module.module.definitions {
                let exclusion = exclusion(def, &module.effects[&def.name.text]);
                for (ordinal, row) in rows(def).into_iter().enumerate() {
                    if exclusion.is_none() {
                        index.insert((row.line, row.kind), sites.len());
                    }
                    sites.push(Site {
                        file: file.clone(),
                        definition: def.name.text.clone(),
                        kind: row.kind,
                        line: row.line,
                        ordinal,
                        exclusion,
                        hits: exclusion.is_none().then(Count::default),
                        checked_failures: BTreeMap::new(),
                        baseline: None,
                    });
                }
            }
        }
        Self {
            sites,
            locations,
            executions: Count::default(),
            lost_marks: false,
            lines_this_run: BTreeSet::new(),
        }
    }

    pub(super) fn mark_loss(&mut self) {
        self.lost_marks = true;
    }

    pub(super) fn record(&mut self, linked: &Linked, event: CoverageEvent) {
        let (line, kinds, failure) = match event {
            CoverageEvent::Run => {
                self.executions.add(1);
                self.lines_this_run.clear();
                return;
            }
            CoverageEvent::Mark {
                line,
                function: true,
            } => (line, &[Kind::Function][..], None),
            CoverageEvent::Mark {
                line,
                function: false,
            } => (line, &[Kind::Line][..], None),
            CoverageEvent::Operation {
                line,
                contract: false,
                failure,
            } => (line, &[Kind::Line][..], failure),
            CoverageEvent::Operation {
                line,
                contract: true,
                failure,
            } => (line, &[Kind::Requires, Kind::Ensures][..], failure),
        };
        let Some((file, line)) = linked.origin(line) else {
            return;
        };
        let Some(index) = self.locations.get(file) else {
            return;
        };
        let Some(&id) = kinds.iter().find_map(|kind| index.get(&(line, *kind))) else {
            return;
        };
        let site = &mut self.sites[id];
        if site.kind != Kind::Line || self.lines_this_run.insert(id) {
            site.hits.as_mut().unwrap().add(1);
        }
        if let Some(failure) = failure {
            site.checked_failures.entry(failure).or_default().add(1);
        }
    }

    fn finish(
        self,
        suite: &NativeSuite,
        seed: u64,
        tests: TestReport,
        baseline: Option<Baseline>,
    ) -> Report {
        let totals = |kind| {
            let mut totals = Totals::default();
            for site in self.sites.iter().filter(|s| s.kind == kind && s.selected()) {
                totals.raw += 1;
                if let Some(hits) = site.hits {
                    totals.eligible += 1;
                    totals.reached += usize::from(hits.value != 0);
                }
            }
            totals
        };
        let summary = Summary {
            functions: totals(Kind::Function),
            lines: totals(Kind::Line),
            requires: totals(Kind::Requires),
            ensures: totals(Kind::Ensures),
        };
        let lower_bound = self.lost_marks
            || self.executions.overflow
            || self.sites.iter().any(|s| {
                s.hits.is_some_and(|hits| hits.overflow)
                    || s.checked_failures.values().any(|count| count.overflow)
            });
        let complete = !lower_bound
            && self.executions.value > 0
            && tests.failed == 0
            && tests.unsupported == 0
            && tests.inconclusive == 0
            && baseline
                .as_ref()
                .is_none_or(|base| base.unavailable_files.is_empty());
        Report {
            schema: "tessera.test-coverage/1",
            target: "cpu_native_test_graph",
            source_snapshot: suite.source_snapshot().to_hex().to_string(),
            runtime_build: env!("TESSERA_BUILD_ID"),
            bounds: NativeSuite::run_bounds(seed),
            source_mark_limit_per_case: MARKS_PER_CASE,
            tests: TestTotals {
                passed: tests.passed,
                failed: tests.failed,
                unsupported: tests.unsupported,
                inconclusive: tests.inconclusive,
                cases: tests
                    .cases
                    .into_iter()
                    .map(|case| TestCase {
                        id: case.id,
                        status: case.status,
                    })
                    .collect(),
            },
            executions: self.executions,
            lower_bound,
            complete,
            baseline,
            summary,
            sites: self.sites,
            unavailable: UNAVAILABLE,
            lcov_omits: "Only selected eligible source lines are exported; no match status, functions, contracts, checked failures, exclusions, targets or evidence completeness.",
            gate: None,
        }
    }
}

fn definitions(module: &Module) -> BTreeMap<&str, &Definition> {
    module
        .definitions
        .iter()
        .map(|def| (def.name.text.as_str(), def))
        .collect()
}

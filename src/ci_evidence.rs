//! The CI gate combines exit criteria; its component evidence stays independent.
use crate::worker::LeanBackend;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{BufReader, ErrorKind},
    path::{Path, PathBuf},
    process::ExitCode,
};
use tessera::{
    Graph, Safety,
    modules::{NativeSuite, Project, Target},
    testing::{Report, RunBounds, Status},
    verification::{Claim, Session, lean},
};

const SCHEMA: &str = "tessera.ci-evidence";
const VERSION: u32 = 1;
const CHECKER: &str = "Lean 4.36.0";
const PROOF_BOUNDARY: &str = "selected local Lean list-model claims; trusts graph lowering and Rust execution; does not prove executable correctness";

pub enum Policy<'a> {
    TestsOnly,
    Prove,
    RequireReport(&'a Path),
}

impl Policy<'_> {
    fn label(&self) -> &'static str {
        match self {
            Self::TestsOnly => "tests_only",
            Self::Prove => "require_fresh_proof",
            Self::RequireReport(_) => "require_proof_report",
        }
    }
}

#[derive(Serialize)]
struct EvidenceReport {
    schema: &'static str,
    version: u32,
    outcome: Status,
    policy: &'static str,
    snapshot: Option<Snapshot>,
    bounds: RunBounds,
    target: &'static str,
    numerical_policy: &'static str,
    runtime_assumptions: [&'static str; 2],
    test_status: Status,
    tests: Option<Report>,
    entry_analysis: Option<EntryAnalysis>,
    unresolved_obligations: Vec<String>,
    proof: Proof,
    setup_error: Option<String>,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    source: String,
    edition: String,
    module: PathBuf,
}

#[derive(Serialize)]
struct EntryAnalysis {
    status: &'static str,
    contracts: Vec<String>,
    runtime_conditions: Vec<String>,
    missing_implementations: Vec<String>,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ProofStatus {
    NotEvaluated,
    NotRequested,
    Missing,
    Unsupported,
    Conditional,
    Stale,
    Invalid,
    Unconfirmed,
    Confirmed,
}

#[derive(Serialize)]
struct Proof {
    status: ProofStatus,
    boundary: &'static str,
    scope: Option<ProofScope>,
    obligations: Vec<String>,
    receipts: Vec<Receipt>,
    reason: Option<String>,
}

impl Proof {
    fn new() -> Self {
        Self {
            status: ProofStatus::NotEvaluated,
            boundary: PROOF_BOUNDARY,
            scope: None,
            obligations: vec![],
            receipts: vec![],
            reason: None,
        }
    }

    fn unavailable(&mut self, status: ProofStatus, reason: impl Into<String>) {
        self.status = status;
        self.reason = Some(reason.into());
    }
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct ProofScope {
    snapshot: Snapshot,
    definition: String,
    environment: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    statement: String,
    checker: String,
    rule: String,
    axioms: Vec<String>,
}

// Read only the proof from a trusted CI report; its runtime results are never
// reused. Scope and the exact statement set are checked against this run.
#[derive(Deserialize)]
struct PriorReport {
    schema: String,
    version: u32,
    proof: PriorProof,
}

#[derive(Deserialize)]
struct PriorProof {
    status: ProofStatus,
    scope: Option<ProofScope>,
    receipts: Vec<Receipt>,
}

pub fn run(path: &str, seed: u64, policy: Policy<'_>) -> Result<ExitCode, String> {
    let mut report = EvidenceReport {
        schema: SCHEMA,
        version: VERSION,
        outcome: Status::Failed,
        policy: policy.label(),
        snapshot: None,
        bounds: NativeSuite::run_bounds(seed),
        target: "cpu_unoptimized_native_graph",
        numerical_policy: "checked i64; finite f64; exact unless assertNear specifies tolerances",
        runtime_assumptions: ["no host grants or providers", "fresh state per native case"],
        test_status: Status::Inconclusive,
        tests: None,
        entry_analysis: None,
        unresolved_obligations: vec![],
        proof: Proof::new(),
        setup_error: None,
    };
    match Project::discover_tests(path) {
        Ok(suite) => {
            let project = &suite.project;
            let entry = &project.workspace.entry;
            let package = &project.workspace.packages[&project.workspace.root];
            let snapshot = Snapshot {
                source: suite.source_snapshot().to_hex().to_string(),
                edition: package.edition.to_owned(),
                module: relative_module(project, entry),
            };
            check_entry(project, &snapshot, &policy, &mut report);
            report.snapshot = Some(snapshot);
            let tests = suite.run_seeded(seed);
            report.test_status = if tests.failed > 0 {
                Status::Failed
            } else if tests.inconclusive > 0 || tests.cases.is_empty() {
                Status::Inconclusive
            } else if tests.unsupported > 0 {
                Status::Unsupported
            } else {
                Status::Passed
            };
            report.tests = Some(tests);
            if report.test_status == Status::Passed
                && (matches!(policy, Policy::TestsOnly)
                    || report.proof.status == ProofStatus::Confirmed)
            {
                report.outcome = Status::Passed;
            }
        }
        Err(error) => report.setup_error = Some(error),
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
    );
    Ok(if report.outcome == Status::Passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn relative_module(project: &Project, file: &Path) -> PathBuf {
    file.strip_prefix(&project.workspace.root)
        .unwrap_or(file)
        .to_owned()
}

fn check_entry(
    project: &Project,
    snapshot: &Snapshot,
    policy: &Policy<'_>,
    report: &mut EvidenceReport,
) {
    let file = &project.workspace.entry;
    let proof = &mut report.proof;
    let Some(definition) = project.entry_definition(None) else {
        proof.unavailable(ProofStatus::Missing, "no selected entry definition");
        return;
    };
    let target = Target {
        module: file.clone(),
        definition: Some(definition.name.text.clone()),
    };
    let holes: Vec<_> = project
        .reachable(&target)
        .iter()
        .filter_map(|target| {
            let def = project.definition(target)?;
            (def.is_hole() && !project.has_host_provider(target)).then(|| {
                format!(
                    "{}::{}",
                    relative_module(project, &target.module).display(),
                    def.name.text
                )
            })
        })
        .collect();
    if !holes.is_empty() {
        report
            .unresolved_obligations
            .extend(holes.iter().map(|hole| format!("implement {hole}")));
        report.entry_analysis = Some(EntryAnalysis {
            status: "conditional",
            contracts: vec![],
            runtime_conditions: vec![],
            missing_implementations: holes,
        });
        proof.unavailable(
            ProofStatus::Conditional,
            "entry depends on missing implementations",
        );
        return;
    }
    let graph = match entry_graph(project, file, definition) {
        Ok(graph) => graph,
        Err(reason) => {
            proof.unavailable(ProofStatus::Unsupported, reason);
            return;
        }
    };
    let analysis = graph.analyze_static();
    report.unresolved_obligations.extend(
        analysis
            .contracts
            .iter()
            .filter_map(|clause| clause.strip_prefix("unconfirmed: ").map(str::to_owned)),
    );
    report.entry_analysis = Some(EntryAnalysis {
        status: match analysis.safety {
            Safety::Safe => "safe",
            Safety::Conditional => "conditional",
            Safety::Impossible => "impossible",
        },
        contracts: analysis.contracts,
        runtime_conditions: analysis.guards,
        missing_implementations: vec![],
    });

    let claims: BTreeSet<_> = graph
        .obligations()
        .into_iter()
        .map(|site| site.claim)
        .chain(graph.contract_sites().into_iter().map(|site| site.claim))
        .collect();
    proof.obligations = claims.iter().map(|&claim| lean::example(claim)).collect();
    if claims.is_empty() {
        proof.unavailable(
            ProofStatus::Missing,
            "no eligible Lean claims for the selected entry",
        );
        return;
    }
    proof.scope = Some(ProofScope {
        snapshot: snapshot.clone(),
        definition: definition.name.text.clone(),
        environment: format!(
            "{}:{}:{}",
            env!("TESSERA_BUILD_ID"),
            blake3::hash(include_bytes!("../verification/StableTop.lean")),
            blake3::hash(include_bytes!("../verification/Worker.lean")),
        ),
    });
    match policy {
        Policy::TestsOnly => proof.status = ProofStatus::NotRequested,
        Policy::Prove => match Session::new(LeanBackend::default()).check(&graph) {
            Ok(result)
                if result
                    .receipts
                    .iter()
                    .all(|r| r.evidence.checker == CHECKER) =>
            {
                proof.status = ProofStatus::Confirmed;
                proof.receipts = result
                    .receipts
                    .into_iter()
                    .map(|receipt| Receipt {
                        statement: lean::example(receipt.claim),
                        checker: receipt.evidence.checker,
                        rule: receipt.evidence.rule.to_owned(),
                        axioms: receipt.evidence.axioms,
                    })
                    .collect();
            }
            Ok(_) => proof.unavailable(ProofStatus::Unconfirmed, format!("requires {CHECKER}")),
            Err(error) => proof.unavailable(ProofStatus::Unconfirmed, error),
        },
        Policy::RequireReport(path) => use_prior_report(path, &claims, proof),
    }
    if proof.status != ProofStatus::Confirmed {
        report
            .unresolved_obligations
            .extend(proof.obligations.iter().cloned());
    }
}

fn entry_graph(
    project: &Project,
    file: &Path,
    definition: &tessera::modules::Definition,
) -> Result<Graph, String> {
    let linked = project.link_definition(file, definition)?;
    if linked.requires_linked_scalars()
        || linked.ordered_plan()?.is_some()
        || !tessera::report_header(&linked.source)
            && tessera::composite::Program::uses_extensions(&linked.source)
    {
        return Err("the composite frontend has no CI Lean proof support".into());
    }
    tessera::parse(&linked.source).map_err(|error| linked.diagnostic(error))
}

fn use_prior_report(path: &Path, claims: &BTreeSet<Claim>, proof: &mut Proof) {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) => {
            let status = if error.kind() == ErrorKind::NotFound {
                ProofStatus::Missing
            } else {
                ProofStatus::Invalid
            };
            proof.unavailable(status, format!("cannot open proof report: {error}"));
            return;
        }
    };
    let prior: PriorReport = match serde_json::from_reader(BufReader::new(file)) {
        Ok(prior) if valid_schema(&prior) => prior,
        _ => {
            proof.unavailable(
                ProofStatus::Invalid,
                "invalid or unsupported CI proof report",
            );
            return;
        }
    };
    if prior.proof.scope != proof.scope {
        proof.unavailable(
            ProofStatus::Stale,
            "proof snapshot, entry or toolchain changed",
        );
    } else if prior.proof.status != ProofStatus::Confirmed {
        proof.unavailable(ProofStatus::Missing, "report has no confirmed proof");
    } else if !prior
        .proof
        .receipts
        .iter()
        .zip(claims)
        .all(|(receipt, &claim)| {
            receipt.statement == lean::example(claim)
                && receipt.rule == lean::theorem(claim)
                && receipt.checker == CHECKER
                && crate::worker::allowed_axioms(&receipt.axioms)
        })
        || prior.proof.receipts.len() != claims.len()
    {
        proof.unavailable(
            ProofStatus::Invalid,
            "receipts do not match the required claim set",
        );
    } else {
        proof.status = ProofStatus::Confirmed;
        proof.receipts = prior.proof.receipts;
    }
}

fn valid_schema(report: &PriorReport) -> bool {
    report.schema == SCHEMA && report.version == VERSION
}

//! The CI gate combines exit criteria; its component evidence stays independent.
use crate::worker::{ALLOWED_AXIOMS, CHECKER, LeanBackend, allowed_axioms};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{BufReader, ErrorKind},
    path::{Path, PathBuf},
    process::ExitCode,
};
use tessera::{
    Graph, Safety,
    modules::{NativeSuite, Project, Target},
    testing::{Report, RunBounds, Status},
    verification::{Application, Backend, Claim, lean},
};

pub(crate) const SCHEMA: &str = "tessera.ci-evidence";
pub(crate) const VERSION: u32 = 2;
pub(crate) const TARGET: &str = "cpu_unoptimized_native_graph";
pub(crate) const NUMERICS: &str =
    "checked i64; finite f64; exact unless assertNear specifies tolerances";
const PROOF_BOUNDARY: &str = "selected local Lean list-model claims; trusts graph lowering and Rust execution; does not prove executable correctness";
pub(crate) const RUNTIME_ASSUMPTIONS: [&str; 2] =
    ["no host grants or providers", "fresh state per native case"];

#[derive(Clone, Copy)]
pub enum Policy<'a> {
    TestsOnly,
    Prove,
    RequireReport(&'a Path),
    ReuseReport(&'a Path),
}

impl Policy<'_> {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::TestsOnly => "tests_only",
            Self::Prove => "require_fresh_proof",
            Self::RequireReport(_) => "require_proof_report",
            Self::ReuseReport(_) => "reuse_proof_report",
        }
    }
}

#[derive(Serialize)]
pub(crate) struct EvidenceReport {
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
    #[serde(flatten)]
    entry: EntryEvidence,
    setup_error: Option<String>,
}

#[derive(Serialize)]
struct Snapshot {
    source: String,
    edition: String,
    module: PathBuf,
}

#[derive(Serialize)]
pub(crate) struct EntryAnalysis {
    pub(crate) status: &'static str,
    pub(crate) contracts: Vec<String>,
    pub(crate) runtime_conditions: Vec<String>,
    pub(crate) missing_implementations: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct EntryEvidence {
    pub(crate) entry_analysis: Option<EntryAnalysis>,
    unresolved_obligations: Vec<String>,
    pub(crate) proof: Proof,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProofStatus {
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
pub(crate) struct Proof {
    pub(crate) status: ProofStatus,
    pub(crate) boundary: &'static str,
    pub(crate) scope: Option<ProofScope>,
    obligations: Vec<String>,
    pub(crate) applications: BTreeMap<String, Obligation>,
    pub(crate) receipts: Vec<Receipt>,
    reused: usize,
    checked: usize,
    pub(crate) reason: Option<String>,
    #[serde(skip)]
    pub(crate) reused_ids: BTreeSet<String>,
}

impl Proof {
    fn new() -> Self {
        Self {
            status: ProofStatus::NotEvaluated,
            boundary: PROOF_BOUNDARY,
            scope: None,
            obligations: vec![],
            applications: BTreeMap::new(),
            receipts: vec![],
            reused: 0,
            checked: 0,
            reason: None,
            reused_ids: BTreeSet::new(),
        }
    }

    fn unavailable(&mut self, status: ProofStatus, reason: impl Into<String>) {
        self.status = status;
        self.reason = Some(reason.into());
    }
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProofScope {
    tool: String,
    policy: String,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Obligation {
    pub(crate) dependencies: String,
    pub(crate) entry_assumptions: Vec<String>,
    pub(crate) statement: String,
    pub(crate) rule: String,
}

impl Obligation {
    fn new(application: &Application) -> Self {
        Self {
            dependencies: application.dependencies.clone(),
            entry_assumptions: application.entry_assumptions.clone(),
            statement: lean::example(application.claim),
            rule: lean::theorem(application.claim).to_owned(),
        }
    }

    fn key(&self) -> String {
        fingerprint("tessera CI proof application v2", self)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Receipt {
    pub(crate) application: String,
    checker: String,
    rule: String,
    pub(crate) axioms: Vec<String>,
}

// Read only the proof from a trusted CI report; its runtime results are never
// reused. Scope and the exact statement set are checked against this run.
#[derive(Deserialize)]
struct PriorReport {
    schema: String,
    version: u32,
    policy: String,
    target: String,
    numerical_policy: String,
    runtime_assumptions: Vec<String>,
    proof: PriorProof,
}

#[derive(Deserialize)]
struct PriorProof {
    status: ProofStatus,
    boundary: String,
    scope: Option<ProofScope>,
    applications: BTreeMap<String, Obligation>,
    receipts: Vec<Receipt>,
}

pub fn run(path: &str, seed: u64, policy: Policy<'_>) -> Result<ExitCode, String> {
    let report = evaluate(Path::new(path), seed, policy);
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
    );
    Ok(if report.passed() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

impl EvidenceReport {
    pub(crate) fn passed(&self) -> bool {
        self.outcome == Status::Passed
    }

    pub(crate) fn proof_scope(&self) -> Option<(&str, &str)> {
        self.entry
            .proof
            .scope
            .as_ref()
            .map(|scope| (scope.tool.as_str(), scope.policy.as_str()))
    }
}

pub(crate) fn evaluate(path: &Path, seed: u64, policy: Policy<'_>) -> EvidenceReport {
    let mut report = EvidenceReport {
        schema: SCHEMA,
        version: VERSION,
        outcome: Status::Failed,
        policy: policy.label(),
        snapshot: None,
        bounds: NativeSuite::run_bounds(seed),
        target: TARGET,
        numerical_policy: NUMERICS,
        runtime_assumptions: RUNTIME_ASSUMPTIONS,
        test_status: Status::Inconclusive,
        tests: None,
        entry: EntryEvidence::empty(),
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
            report.entry = check_entry(project, project.entry_definition(None), &policy);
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
                    || report.entry.proof.status == ProofStatus::Confirmed)
            {
                report.outcome = Status::Passed;
            }
        }
        Err(error) => report.setup_error = Some(error),
    }
    report
}

pub(crate) fn relative_module(project: &Project, file: &Path) -> PathBuf {
    file.strip_prefix(&project.workspace.root)
        .unwrap_or(file)
        .to_owned()
}

impl EntryEvidence {
    fn empty() -> Self {
        Self {
            entry_analysis: None,
            unresolved_obligations: vec![],
            proof: Proof::new(),
        }
    }
}

pub(crate) fn check_entry(
    project: &Project,
    definition: Option<&tessera::modules::Definition>,
    policy: &Policy<'_>,
) -> EntryEvidence {
    let mut evidence = EntryEvidence::empty();
    collect_entry(project, definition, policy, &mut evidence);
    evidence
}

fn collect_entry(
    project: &Project,
    definition: Option<&tessera::modules::Definition>,
    policy: &Policy<'_>,
    report: &mut EntryEvidence,
) {
    let file = &project.workspace.entry;
    let proof = &mut report.proof;
    let Some(definition) = definition else {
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
    let (graph, applications) = match entry_graph(project, &target, definition) {
        Ok(result) => result,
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

    let claims: BTreeSet<_> = applications
        .iter()
        .map(|application| application.claim)
        .collect();
    proof.obligations = claims.iter().map(|&claim| lean::example(claim)).collect();
    let required = applications
        .iter()
        .map(|application| {
            let obligation = Obligation::new(application);
            let key = obligation.key();
            proof.applications.insert(key.clone(), obligation);
            (key, application.claim)
        })
        .collect();
    if claims.is_empty() {
        proof.unavailable(
            ProofStatus::Missing,
            "no eligible Lean claims for the selected entry",
        );
        return;
    }
    check_proofs(policy, &required, proof);
    let covered: BTreeSet<_> = proof
        .receipts
        .iter()
        .map(|receipt| &receipt.application)
        .collect();
    let uncovered: BTreeSet<_> = required
        .iter()
        .filter(|(key, _)| !covered.contains(key))
        .map(|(_, &claim)| claim)
        .collect();
    report
        .unresolved_obligations
        .extend(uncovered.into_iter().map(lean::example));
}

fn entry_graph(
    project: &Project,
    target: &Target,
    definition: &tessera::modules::Definition,
) -> Result<(Graph, Vec<Application>), String> {
    let linked = project.link_definition(&target.module, definition)?;
    if linked.requires_linked_scalars()
        || linked.ordered_plan()?.is_some()
        || !tessera::report_header(&linked.source)
            && tessera::composite::Program::uses_extensions(&linked.source)
    {
        return Err("the composite frontend has no CI Lean proof support".into());
    }
    project.proof_applications(target, &linked)
}

fn fingerprint(domain: &str, value: &impl Serialize) -> String {
    blake3::Hasher::new_derive_key(domain)
        .update(&serde_json::to_vec(value).expect("serializable proof identity"))
        .finalize()
        .to_hex()
        .to_string()
}

fn check_proofs(policy: &Policy<'_>, required: &BTreeMap<String, Claim>, proof: &mut Proof) {
    let prior = match policy {
        Policy::TestsOnly => {
            proof.status = ProofStatus::NotRequested;
            return;
        }
        Policy::Prove => None,
        Policy::RequireReport(path) | Policy::ReuseReport(path) => match read_prior(path) {
            Ok(prior) => Some(prior),
            Err((status, reason)) => {
                proof.unavailable(status, reason);
                return;
            }
        },
    };
    let (mut backend, tool) = match LeanBackend::for_ci() {
        Ok(value) => value,
        Err(error) => {
            proof.unavailable(
                ProofStatus::Unconfirmed,
                format!("cannot identify {CHECKER}: {error}"),
            );
            return;
        }
    };
    proof.scope = Some(ProofScope {
        tool,
        policy: fingerprint(
            "tessera CI proof policy v2",
            &(
                PROOF_BOUNDARY,
                TARGET,
                NUMERICS,
                RUNTIME_ASSUMPTIONS,
                CHECKER,
                ALLOWED_AXIOMS,
            ),
        ),
    });
    if let Some(prior) = prior {
        if prior.scope != proof.scope {
            let reason = if prior.scope.as_ref().map(|scope| &scope.tool)
                != proof.scope.as_ref().map(|scope| &scope.tool)
            {
                "proof checker changed"
            } else {
                "proof admission policy changed"
            };
            proof.unavailable(ProofStatus::Stale, reason);
            return;
        }
        proof.receipts = prior
            .receipts
            .into_iter()
            .filter(|receipt| proof.applications.contains_key(&receipt.application))
            .collect();
        proof.reused = proof.receipts.len();
        proof.reused_ids = proof
            .receipts
            .iter()
            .map(|receipt| receipt.application.clone())
            .collect();
    }

    let covered: BTreeSet<_> = proof
        .receipts
        .iter()
        .map(|receipt| &receipt.application)
        .collect();
    let pending: Vec<_> = required
        .iter()
        .filter(|(key, _)| !covered.contains(key))
        .collect();
    if pending.is_empty() {
        proof.status = ProofStatus::Confirmed;
        return;
    }
    if matches!(policy, Policy::RequireReport(_)) {
        proof.unavailable(
            ProofStatus::Stale,
            "some proof applications or their dependencies changed",
        );
        return;
    }

    let claims = pending
        .iter()
        .map(|(_, claim)| **claim)
        .collect::<BTreeSet<_>>();
    let evidence = match backend.check(&claims.iter().copied().collect::<Vec<_>>()) {
        Ok(evidence)
            if evidence.keys().eq(&claims)
                && evidence.values().all(|item| item.checker == CHECKER) =>
        {
            evidence
        }
        Ok(_) => {
            proof.unavailable(
                ProofStatus::Unconfirmed,
                format!("requires complete {CHECKER} evidence"),
            );
            return;
        }
        Err(error) => {
            proof.unavailable(ProofStatus::Unconfirmed, error);
            return;
        }
    };
    proof.checked = pending.len();
    proof
        .receipts
        .extend(pending.into_iter().map(|(key, claim)| {
            let item = &evidence[claim];
            Receipt {
                application: key.clone(),
                checker: item.checker.clone(),
                rule: item.rule.to_owned(),
                axioms: item.axioms.clone(),
            }
        }));
    proof
        .receipts
        .sort_unstable_by(|a, b| a.application.cmp(&b.application));
    proof.status = ProofStatus::Confirmed;
}

fn read_prior(path: &Path) -> Result<PriorProof, (ProofStatus, String)> {
    let file = File::open(path).map_err(|error| {
        let status = if error.kind() == ErrorKind::NotFound {
            ProofStatus::Missing
        } else {
            ProofStatus::Invalid
        };
        (status, format!("cannot open proof report: {error}"))
    })?;
    let invalid = || {
        (
            ProofStatus::Invalid,
            "invalid or unsupported CI proof report".into(),
        )
    };
    let prior: PriorReport =
        serde_json::from_reader(BufReader::new(file)).map_err(|_| invalid())?;
    if prior.schema != SCHEMA || prior.version != VERSION {
        return Err(invalid());
    }
    if prior.proof.boundary != PROOF_BOUNDARY
        || prior.target != TARGET
        || prior.numerical_policy != NUMERICS
        || prior.runtime_assumptions != RUNTIME_ASSUMPTIONS
    {
        return Err((
            ProofStatus::Stale,
            "proof boundary or runtime policy changed".into(),
        ));
    }
    let receipt_ids: BTreeSet<_> = prior
        .proof
        .receipts
        .iter()
        .map(|receipt| &receipt.application)
        .collect();
    if receipt_ids.len() != prior.proof.receipts.len()
        || !prior
            .proof
            .applications
            .iter()
            .all(|(key, application)| *key == application.key())
        || !prior.proof.receipts.iter().all(|receipt| {
            receipt.checker == CHECKER
                && allowed_axioms(&receipt.axioms)
                && prior
                    .proof
                    .applications
                    .get(&receipt.application)
                    .is_some_and(|application| receipt.rule == application.rule)
        })
        || prior.proof.status == ProofStatus::Confirmed
            && (prior.proof.applications.is_empty()
                || receipt_ids.len() != prior.proof.applications.len())
    {
        return Err(invalid());
    }
    if prior.proof.receipts.is_empty() {
        return Err((
            ProofStatus::Missing,
            "report has no confirmed proof applications".into(),
        ));
    }
    if !matches!(
        prior.policy.as_str(),
        "require_fresh_proof" | "require_proof_report" | "reuse_proof_report"
    ) || !matches!(
        prior.proof.status,
        ProofStatus::Confirmed | ProofStatus::Stale | ProofStatus::Unconfirmed
    ) || prior.proof.scope.is_none()
    {
        return Err(invalid());
    }
    Ok(prior.proof)
}

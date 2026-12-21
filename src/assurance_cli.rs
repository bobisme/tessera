//! Inspect evidence for one resolved entry without running tests or binding providers.
use crate::{
    ci_evidence::{self, Policy, ProofStatus, relative_module},
    worker::{ALLOWED_AXIOMS, CHECKER},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, process::ExitCode};
use tessera::modules::{AdequacyReport, Capability, Project, Target, semantic_diff::SnapshotId};

pub(crate) const USAGE: &str = "\
tessera assurance (manifest|assumptions) PATH [--only NAME] [--json] [--account PARAM:FIELD] [--allow CAPABILITY]... [--prove | --require-proof CI.json | --reuse-proof CI.json]
tessera assurance (manifest|assumptions) PATH --machine (check|monitor|liveness) [machine options]";

#[derive(Clone, Copy)]
enum View {
    Manifest,
    Assumptions,
}

impl View {
    fn parse(name: &str) -> Result<Self, String> {
        match name {
            "manifest" => Ok(Self::Manifest),
            "assumptions" => Ok(Self::Assumptions),
            _ => Err(format!("usage: {USAGE}")),
        }
    }

    fn schema(self) -> &'static str {
        match self {
            Self::Manifest => "tessera.assurance-manifest",
            Self::Assumptions => "tessera.assumptions",
        }
    }
}

struct Query<'a> {
    view: View,
    path: &'a str,
    only: Option<&'a str>,
    account: Option<(&'a str, &'a str)>,
    allow: Vec<String>,
    policy: Policy<'a>,
}

#[derive(Serialize)]
struct Report {
    schema: &'static str,
    version: u32,
    tessera_version: &'static str,
    status: &'static str,
    requested_path: String,
    requested_definition: Option<String>,
    snapshot: Option<SnapshotId>,
    subject: Option<Value>,
    assumptions: Option<Value>,
    unresolved_obligations: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    evidence: Option<Evidence>,
    setup_error: Option<String>,
}

#[derive(Serialize)]
struct Evidence {
    entry_analysis: Option<ci_evidence::EntryAnalysis>,
    proof: ci_evidence::Proof,
    adequacy: Option<AdequacyReport>,
}

pub(crate) fn run(args: &[String]) -> Result<ExitCode, String> {
    if args == ["--help"]
        || matches!(args, [view, flag] if matches!(view.as_str(), "manifest" | "assumptions") && flag == "--help")
    {
        println!("usage: {USAGE}");
        return Ok(ExitCode::SUCCESS);
    }
    if let [view, path, marker, command, flags @ ..] = args
        && marker == "--machine"
    {
        return machine_report(View::parse(view)?, path, command, flags);
    }
    let query = parse(args)?;
    let mut report = Report {
        schema: query.view.schema(),
        version: 1,
        tessera_version: env!("CARGO_PKG_VERSION"),
        status: "reported",
        requested_path: query.path.into(),
        requested_definition: query.only.map(str::to_owned),
        snapshot: None,
        subject: None,
        assumptions: None,
        unresolved_obligations: vec![],
        evidence: None,
        setup_error: None,
    };
    let result =
        Project::load(query.path).and_then(|project| collect(&query, &project, &mut report));
    if let Err(reason) = result {
        report.status = "unavailable";
        report
            .unresolved_obligations
            .push(json!({"kind": "subject", "status": "unavailable", "reason": reason}));
        report.setup_error = Some(reason);
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
    );
    Ok(if report.setup_error.is_none() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn machine_report(
    view: View,
    path: &str,
    command: &str,
    flags: &[String],
) -> Result<ExitCode, String> {
    if !matches!(command, "check" | "monitor" | "liveness") {
        return Err(format!("usage: {USAGE}"));
    }
    let mut output = json!({
        "schema": view.schema(),
        "version": 1,
        "tessera_version": env!("CARGO_PKG_VERSION"),
        "requested_path": path,
        "requested_machine_command": command,
    });
    let exit = match crate::machine_cli::run_report(command, path, flags) {
        Ok(report) => {
            output["status"] = json!("reported");
            output["snapshot"] = json!(report.subject.snapshot);
            output["subject"] = json!(report.subject);
            output["context_id"] = json!(report.context_id);
            output["setup_error"] = Value::Null;
            output["assumptions"] = json!({
                "query": report.query,
                "provenance": "local_cpu_interpreter",
                "environmental_declarations": match (&report.temporal, &report.liveness) {
                    (Some(_), _) => Some("caller_declared_unverified"),
                    (_, Some(_)) => Some("model_predicates_only"),
                    _ => None,
                },
                "execution_grants": [],
                "external_providers": "not_exercised",
            });
            let mut unresolved = vec![json!({
                "kind": "external_outcomes", "status": "unverified",
                "reason": "commands are modeled intents; replay uses supplied input events",
            })];
            if let Some(temporal) = &report.temporal {
                unresolved.push(json!({
                    "kind": "eventuality", "status": "unverified",
                    "reason": "finite reachability and declarations do not establish eventual response",
                }));
                unresolved.extend(
                    temporal
                        .findings
                        .iter()
                        .map(|finding| json!({"kind": "temporal_adequacy", "finding": finding})),
                );
            }
            if let Some(liveness) = &report.liveness {
                output["assumptions"]["liveness_conclusion"] = json!(liveness.conclusion);
                unresolved.push(json!({
                    "kind": "fairness_in_deployment", "status": "unverified",
                    "reason": "fairness predicates classify modeled cycles; they do not establish provider or scheduler behavior in deployment",
                }));
                if matches!(
                    liveness.conclusion,
                    tessera::modules::machine::LivenessConclusion::Inconclusive
                ) {
                    unresolved.push(json!({
                        "kind": "eventuality", "status": "inconclusive",
                        "reason": "the liveness exploration did not close the model",
                    }));
                }
            }
            output["unresolved_obligations"] = json!(unresolved);
            if matches!(view, View::Manifest) {
                output["evidence"] = json!({"machine": report});
            }
            ExitCode::SUCCESS
        }
        Err(reason) => {
            output["status"] = json!("unavailable");
            output["setup_error"] = json!(reason);
            output["unresolved_obligations"] =
                json!([{"kind": "subject", "status": "unavailable", "reason": reason}]);
            ExitCode::FAILURE
        }
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&output).map_err(|error| error.to_string())?
    );
    Ok(exit)
}

fn parse(args: &[String]) -> Result<Query<'_>, String> {
    let usage = || format!("usage: {USAGE}");
    let [view, path, flags @ ..] = args else {
        return Err(usage());
    };
    let view = View::parse(view)?;
    if path.starts_with('-') {
        return Err(usage());
    }
    let mut only = None;
    let mut account = None;
    let mut policy = None;
    let mut allow = vec![];
    let mut flags = flags.iter().map(String::as_str);
    while let Some(flag) = flags.next() {
        let mut value = || {
            flags
                .next()
                .filter(|s| !s.is_empty() && !s.starts_with("--"))
                .ok_or_else(usage)
        };
        match flag {
            "--json" => {}
            "--only" if only.is_none() => only = Some(value()?),
            "--account" if account.is_none() => {
                let pair = value()?
                    .split_once(':')
                    .filter(|(parameter, field)| !parameter.is_empty() && !field.is_empty())
                    .ok_or("--account expects PARAM:FIELD")?;
                account = Some(pair);
            }
            "--allow" => {
                let name = value()?;
                Capability::named(name)
                    .ok_or_else(|| format!("unknown authority capability '{name}'"))?;
                allow.push(name.to_owned());
            }
            "--prove" if policy.is_none() => policy = Some(Policy::Prove),
            "--require-proof" if policy.is_none() => {
                policy = Some(Policy::RequireReport(Path::new(value()?)));
            }
            "--reuse-proof" if policy.is_none() => {
                policy = Some(Policy::ReuseReport(Path::new(value()?)));
            }
            _ => return Err(usage()),
        }
    }
    allow.sort_unstable();
    allow.dedup();
    Ok(Query {
        view,
        path,
        only,
        account,
        allow,
        policy: policy.unwrap_or(Policy::TestsOnly),
    })
}

fn collect(query: &Query<'_>, project: &Project, report: &mut Report) -> Result<(), String> {
    report.snapshot = Some(SnapshotId::of(project)?);
    let entry = &project.workspace.entry;
    let package = &project.workspace.packages[&project.workspace.root];
    let definition = project
        .entry_definition(query.only)
        .ok_or_else(|| match query.only {
            Some(name) => format!("no local definition '{name}'"),
            None => "no selected entry definition".into(),
        })?;
    let target = Target {
        module: entry.clone(),
        definition: Some(definition.name.text.clone()),
    };
    report.subject = Some(json!({
        "module": relative_module(project, entry).to_string_lossy(),
        "definition": definition.name.text,
        "line": definition.name.line + 1,
        "package": package.name,
        "package_version": package.version,
        "edition": package.edition,
        "source_snapshot": project.source_snapshot().to_hex().to_string(),
    }));

    let mut clauses = vec![];
    let mut providers = vec![];
    for dependency in project.reachable(&target) {
        let Some(def) = project.definition(&dependency) else {
            continue;
        };
        let module = relative_module(project, &dependency.module);
        let source = module.to_string_lossy();
        clauses.extend(def.clauses.iter().map(|clause| {
            json!({
                "kind": clause.text.split_whitespace().next(),
                "module": source,
                "definition": def.name.text,
                "line": clause.line + 1,
                "text": clause.text,
                "status": "declared",
            })
        }));
        if project.has_host_provider(&dependency) {
            providers.push(json!({
                "module": source, "definition": def.name.text, "line": def.name.line + 1,
                "status": "unbound", "implementation_version": null,
            }));
        }
    }
    let effects = project.effects(&target);
    if !providers.is_empty() {
        report.unresolved_obligations.push(json!({
            "kind": "external_provider",
            "status": "unverified",
            "reason": "deployment bindings, grants, and provider behavior were not verified",
        }));
    }
    if effects.is_some_and(|effects| effects.unresolved_callback) {
        report.unresolved_obligations.push(json!({
            "kind": "callback_effects", "status": "unknown",
            "reason": "effect inference did not resolve every callback",
        }));
    }

    let entry = ci_evidence::check_entry(project, Some(definition), &query.policy);
    let proof = proof_assumptions(query.policy, &entry, &mut report.unresolved_obligations);
    let (adequacy, adequacy_error) = if definition.spec.is_some() {
        match project.spec_adequacy(Some(&definition.name.text), query.account, &query.allow) {
            Ok(report) => (Some(report), None),
            Err(reason) => (None, Some(reason)),
        }
    } else {
        (None, None)
    };
    let search = search_assumptions(
        adequacy.as_ref(),
        adequacy_error.as_deref(),
        query.account,
        &query.allow,
        &mut report.unresolved_obligations,
    );
    report.assumptions = Some(json!({
        "source_clauses": clauses,
        "specification_authority": "not_checked",
        "possible_effects": effects,
        "external_providers": providers,
        "runtime_conditions": entry.entry_analysis.as_ref().map(|analysis| &analysis.runtime_conditions),
        "proof": proof,
        "adequacy": search,
    }));
    if matches!(query.view, View::Manifest) {
        report.evidence = Some(Evidence {
            entry_analysis: entry.entry_analysis,
            proof: entry.proof,
            adequacy,
        });
    }
    Ok(())
}

fn proof_assumptions(
    policy: Policy<'_>,
    entry: &ci_evidence::EntryEvidence,
    unresolved: &mut Vec<Value>,
) -> Value {
    let proof = &entry.proof;
    let receipts: BTreeMap<_, _> = proof
        .receipts
        .iter()
        .map(|receipt| (&receipt.application, receipt))
        .collect();
    let applications: BTreeMap<_, _> = proof
        .applications
        .iter()
        .map(|(id, application)| {
            let receipt = receipts.get(id);
            let provenance = receipt.map(|_| {
                if proof.reused_ids.contains(id) {
                    "trusted_ci_report"
                } else {
                    "local_checker"
                }
            });
            if receipt.is_none() {
                unresolved.push(json!({
                    "kind": "proof_application", "application": id,
                    "status": proof.status,
                }));
            }
            (
                id,
                json!({
                    "statement": application.statement,
                    "rule": application.rule,
                    "dependencies": application.dependencies,
                    "entry_assumptions": application.entry_assumptions,
                    "status": if receipt.is_some() { ProofStatus::Confirmed } else { proof.status },
                    "provenance": provenance,
                    "axioms": receipt.map(|receipt| &receipt.axioms),
                }),
            )
        })
        .collect();
    if proof.applications.is_empty() {
        unresolved.push(
            json!({"kind": "proof_coverage", "status": proof.status, "reason": proof.reason}),
        );
    }
    if let Some(analysis) = &entry.entry_analysis {
        if analysis.status == "impossible" {
            unresolved.push(json!({"kind": "static_entry", "status": "impossible"}));
        }
        unresolved.extend(analysis.missing_implementations.iter().map(
            |name| json!({"kind": "implementation", "status": "missing", "definition": name}),
        ));
        unresolved.extend(analysis.contracts.iter().filter_map(|clause| {
            clause.strip_prefix("unconfirmed: ").map(
                |text| json!({"kind": "static_contract", "status": "unconfirmed", "clause": text}),
            )
        }));
    }
    let prior = match policy {
        Policy::RequireReport(path) | Policy::ReuseReport(path) => Some(path),
        _ => None,
    };
    json!({
        "status": proof.status,
        "reason": proof.reason,
        "policy": if matches!(policy, Policy::TestsOnly) { "describe_only" } else { policy.label() },
        "boundary": proof.boundary,
        "target": ci_evidence::TARGET,
        "numerical_policy": ci_evidence::NUMERICS,
        "ci_runtime_assumptions": ci_evidence::RUNTIME_ASSUMPTIONS,
        "checker": CHECKER,
        "scope": proof.scope,
        "allowed_axioms": ALLOWED_AXIOMS,
        "prior_report": prior.map(|path| json!({
            "path": path, "schema": ci_evidence::SCHEMA, "version": ci_evidence::VERSION,
            "trust": "caller-selected CI report; compatibility checked, authenticity not verified",
        })),
        "applications": applications,
    })
}

fn search_assumptions(
    report: Option<&AdequacyReport>,
    error: Option<&str>,
    account: Option<(&str, &str)>,
    allow: &[String],
    unresolved: &mut Vec<Value>,
) -> Value {
    let status = report.map_or_else(
        || {
            if error.is_some() {
                "unavailable"
            } else {
                "not_applicable"
            }
        },
        |report| report.status,
    );
    let reason = error.or_else(|| report.and_then(|report| report.skipped));
    if status != "not_applicable" {
        unresolved.push(json!({
            "kind": "specification_adequacy", "status": status, "reason": reason,
            "boundary": "bounded search does not establish general adequacy",
        }));
    }
    let findings = report
        .into_iter()
        .flat_map(AdequacyReport::finding_kinds)
        .enumerate()
        .map(|(index, (finding, evidence))| {
            let reference = json!({"index": index, "finding": finding, "evidence": evidence});
            unresolved.push(json!({
                "kind": "adequacy_finding",
                "status": if evidence == "bounded_absence" { "inconclusive" } else { "review_required" },
                "finding": reference,
            }));
            reference
        })
        .collect::<Vec<_>>();
    json!({
        "status": status,
        "reason": reason,
        "engine": "spec --adequacy",
        "version": report.map(|report| report.version),
        "bounds": report.map(|report| &report.bounds),
        "inputs_exhaustive": report.map(|report| report.inputs_exhaustive),
        "returns_exhaustive": report.map(|report| report.returns_exhaustive),
        "account": account.map(|(parameter, field)| json!({"parameter": parameter, "field": field})),
        "review_allowlist": allow,
        "required_authority": report.map(|report| &report.required_authority),
        "execution_grants": [],
        "findings": findings,
    })
}

use crate::ci_evidence::{self, Policy as ProofPolicy};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
};
use tessera::{
    modules::{
        EffectGrants, Project, TestCase, TestCaseId, TestDeclarationId, TestRowId,
        doc_tests::ResultKind,
    },
    testing::{MutationReport, MutationStatus, Report, Status},
};

pub const USAGE: &str = concat!(
    "tessera test [--list] [PATH] [--json] [--seed N]",
    "\n       tessera test [PATH] --examples (FILE.json | -) [--only NAME] [--seed N] [--inputs N] [--json]",
    "\n       tessera test --sim PATH [simulation options]",
    "\n       tessera test --integration [PATH] [--json] (--list | --grants FILE)",
    "\n       tessera test --ci [PATH] [--json] [--seed N] [--prove | --require-proof REPORT.json | --reuse-proof REPORT.json]",
    "\n       tessera test --spec [PATH] [--only NAME] [--json]",
    "\n       tessera test --mutate [PATH] [--json | --write]",
    "\n       tessera test --roundtrip [--seed N] [--draws N] [--save-private FILE]",
    "\n       tessera test --plans [--seed N] [--draws N] [--save FILE]",
    "\n       tessera test --plan-symmetry",
    "\n       tessera test --doc [PATH] [--json] [--publish FILE --grant-destination FILE [--grant-source-links]]"
);

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct IntegrationConfiguration {
    grants: EffectGrants,
    #[serde(default)]
    files: BTreeMap<String, String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
}

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if args.first().is_some_and(|arg| arg == "--sim") {
        return crate::simulation_cli::run(&args[1..]);
    }
    if args.first().is_some_and(|arg| arg == "--plan-symmetry") {
        return crate::plan_test_cli::symmetry(&args[1..]);
    }
    if args.first().is_some_and(|arg| arg == "--plans") {
        return crate::plan_test_cli::run(&args[1..]);
    }
    if args.first().is_some_and(|arg| arg == "--roundtrip") {
        return crate::roundtrip_cli::run(&args[1..]);
    }
    if args.iter().any(|arg| arg == "--examples") {
        return crate::examples_cli::run(args);
    }
    if args.iter().any(|arg| arg == "--coverage") {
        return crate::coverage_cli::run(args, false);
    }
    let (mut list, mut json, mut path, mut seed) = (false, false, None, None);
    let mut spec = false;
    let mut doc = false;
    let mut ci = false;
    let mut mutate = false;
    let mut write = false;
    let mut proof_policy = None;
    let mut only = None;
    let mut publish = None;
    let mut grant = None;
    let mut source_links = false;
    let mut integration = false;
    let mut integration_grants = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--list" if !list => list = true,
            "--json" if !json => json = true,
            "--spec" if !spec => spec = true,
            "--doc" if !doc => doc = true,
            "--ci" if !ci => ci = true,
            "--mutate" if !mutate => mutate = true,
            "--write" if !write => write = true,
            "--prove" if proof_policy.is_none() => proof_policy = Some(ProofPolicy::Prove),
            "--require-proof" if proof_policy.is_none() => {
                let report = Path::new(destination_arg(args.next())?);
                proof_policy = Some(ProofPolicy::RequireReport(report));
            }
            "--reuse-proof" if proof_policy.is_none() => {
                let report = Path::new(destination_arg(args.next())?);
                proof_policy = Some(ProofPolicy::ReuseReport(report));
            }
            "--grant-source-links" if !source_links => source_links = true,
            "--publish" if publish.is_none() => publish = Some(destination_arg(args.next())?),
            "--grant-destination" if grant.is_none() => grant = Some(destination_arg(args.next())?),
            "--only" if only.is_none() => {
                only = Some(
                    args.next()
                        .filter(|value| !value.is_empty() && !value.starts_with('-'))
                        .ok_or("expected a definition name after --only")?
                        .as_str(),
                );
            }
            "--seed" if seed.is_none() => {
                seed = Some(
                    args.next()
                        .and_then(|value| value.parse().ok())
                        .ok_or("expected a u64 property seed after --seed")?,
                );
            }
            "--integration" if !integration => integration = true,
            "--grants" if integration_grants.is_none() => {
                integration_grants = Some(
                    args.next()
                        .filter(|value| !value.is_empty() && !value.starts_with('-'))
                        .ok_or("expected a TOML file after --grants")?,
                );
            }
            value if !value.starts_with('-') && path.is_none() => path = Some(value),
            _ => return Err(format!("usage: {USAGE}")),
        }
    }
    let path = path.unwrap_or(".");
    if write && (!mutate || json) {
        return Err(format!("usage: {USAGE}"));
    }
    if integration {
        if ci
            || spec
            || doc
            || mutate
            || proof_policy.is_some()
            || only.is_some()
            || publish.is_some()
            || grant.is_some()
            || source_links
            || seed.is_some()
            || (list && integration_grants.is_some())
        {
            return Err(format!("usage: {USAGE}"));
        }
        if list {
            return print_list(Project::discover_integration_tests(path)?.cases(), json);
        }
        let file = integration_grants.ok_or("integration test execution requires --grants FILE")?;
        let text = fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
        let config: IntegrationConfiguration = toml::from_str(&text).map_err(|e| {
            format!(
                "{file}: invalid integration provider configuration: {}",
                e.message()
            )
        })?;
        let suite = Project::discover_integration_tests(path)?;
        return print_report(
            &suite.run_with_inputs(&config.grants, &config.files, &config.args, &config.env),
            json,
        );
    }
    if integration_grants.is_some() {
        return Err(format!("usage: {USAGE}"));
    }
    if ci {
        if list
            || spec
            || doc
            || mutate
            || only.is_some()
            || publish.is_some()
            || grant.is_some()
            || source_links
        {
            return Err(format!("usage: {USAGE}"));
        }
        return ci_evidence::run(
            path,
            seed.unwrap_or(0),
            proof_policy.unwrap_or(ProofPolicy::TestsOnly),
        );
    }
    if proof_policy.is_some() {
        return Err(format!("usage: {USAGE}"));
    }
    if doc {
        if spec || mutate || list || seed.is_some() || only.is_some() {
            return Err(format!("usage: {USAGE}"));
        }
        let destination = match (publish, grant) {
            (None, None) if !source_links => None,
            (Some(destination), Some(grant)) if destination == grant => {
                Some(local_destination(destination)?)
            }
            _ => return Err(
                "local publication requires --publish FILE and a matching --grant-destination FILE"
                    .into(),
            ),
        };
        return run_docs(path, json, destination.as_deref(), source_links);
    }
    if publish.is_some() || grant.is_some() || source_links {
        return Err(format!("usage: {USAGE}"));
    }
    if spec {
        if mutate || list || seed.is_some() {
            return Err(format!("usage: {USAGE}"));
        }
        return run_spec(path, only, json);
    }
    if only.is_some() {
        return Err(format!("usage: {USAGE}"));
    }
    if mutate {
        if list || seed.is_some() {
            return Err(format!("usage: {USAGE}"));
        }
        return run_mutations(path, json, write);
    }
    let suite = Project::discover_tests(path)?;
    if list {
        return print_list(&suite.cases, json);
    }
    print_report(&suite.run_seeded(seed.unwrap_or(0)), json)
}

fn print_list(cases: &[TestCase], json: bool) -> Result<ExitCode, String> {
    if json {
        let ids: Vec<_> = cases.iter().map(|case| &case.id).collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&ids).map_err(|e| e.to_string())?
        );
    } else {
        for case in cases {
            println!("{}", identity(&case.id));
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn print_report(report: &Report, json: bool) -> Result<ExitCode, String> {
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(report).map_err(|e| e.to_string())?
        );
    } else {
        for case in &report.cases {
            let status = status_label(case.status);
            println!("{status} {}", identity(&case.id));
            if let Some(detail) = &case.detail {
                println!("  {detail}");
            }
            if let Some(failure) = &case.failure {
                let place = failure.declaration.as_ref().and_then(|span| {
                    Some(format!("{}:{}: ", span.file.as_ref()?.display(), span.line))
                });
                println!("  {}{failure}", place.unwrap_or_default());
            }
            if let Some(counts) = &case.trials {
                println!(
                    "  {} draws; {} valid; {} rejected",
                    counts.draws, counts.valid, counts.rejected
                );
            }
        }
        println!(
            "{}: {} passed; {} failed; {} unsupported; {} inconclusive",
            report.suite, report.passed, report.failed, report.unsupported, report.inconclusive
        );
    }
    let incomplete =
        report.suite == "integration" && (report.unsupported != 0 || report.passed == 0);
    Ok(
        if !incomplete && report.failed == 0 && report.inconclusive == 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        },
    )
}

fn write_missing_tests(
    suite: &tessera::modules::NativeSuite,
    path: &str,
    report: &MutationReport,
) -> Result<(), String> {
    let missing = suite.missing_tests(Path::new(path), report)?;
    missing.write()?;
    for reason in &missing.skipped {
        println!("no test written for {reason}");
    }
    if missing.added.is_empty() {
        println!("added tests: 0");
        return Ok(());
    }
    println!(
        "added tests: {}, which catch {} of the {} surviving changes; review each answer:",
        missing.added.len(),
        missing.caught,
        report.counts.surviving
    );
    for (file, name) in &missing.added {
        println!("  {}: test \"{name}\"", file.display());
    }
    Ok(())
}

fn run_mutations(path: &str, json: bool, write: bool) -> Result<ExitCode, String> {
    let suite = Project::discover_tests(path)?;
    let report = suite.run_mutations()?;
    let counts = &report.counts;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?
        );
    } else {
        for mutant in &report.mutants {
            let site = &mutant.site;
            println!(
                "{} {}:{}:{} {} → {} ({} affected cases)",
                mutant.status.name(),
                site.file.display(),
                site.line,
                site.start + 1,
                mutant.original,
                mutant.replacement,
                mutant.affected_cases
            );
            if let Some(case) = &mutant.case {
                println!("  {}", identity(case));
            }
            if let Some(detail) = &mutant.detail {
                println!("  {detail}");
            }
            if let Some(search) = &mutant.search {
                if let Some(found) = &search.difference {
                    println!("  no test covers {}: {}", found.function, found.input);
                    println!("    original: {}", found.original);
                    println!("    changed:  {}", found.changed);
                    if !found.not_through.is_empty() {
                        println!(
                            "    not seen through {}, which may need a rarer input or never pass this one",
                            found.not_through.join(", ")
                        );
                    }
                } else if search.functions.is_empty() {
                    println!("  not searched: no typed function with drawable inputs reaches it");
                } else {
                    println!(
                        "  no difference found through {}: {} inputs, and the changed operator gave another value in {}",
                        search.functions.join(", "),
                        search.inputs,
                        search.reached
                    );
                }
            }
        }
        if !report.unchanged.is_empty() {
            let names: Vec<_> = report.unchanged.iter().map(String::as_str).collect();
            println!(
                "not changed: {}; mutation does not cover functions that call themselves or that a large program compiles once",
                names.join(", ")
            );
        }
        println!(
            "mutation: {} killed; {} surviving; {} proved equivalent; {} invalid; {} timed out ({} baseline cases; {} properties excluded)",
            counts.killed,
            counts.surviving,
            counts.proved_equivalent,
            counts.invalid,
            counts.timed_out,
            report.baseline_cases,
            report.excluded_properties
        );
    }
    if write {
        write_missing_tests(&suite, path, &report)?;
    }
    Ok(
        if report.mutants.iter().any(|mutant| {
            matches!(
                mutant.status,
                MutationStatus::Killed | MutationStatus::ProvedEquivalent
            )
        }) && counts.surviving == 0
            && counts.invalid == 0
            && counts.timed_out == 0
        {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        },
    )
}

fn destination_arg(arg: Option<&String>) -> Result<&str, String> {
    arg.filter(|value| !value.is_empty() && !value.starts_with('-'))
        .map(String::as_str)
        .ok_or_else(|| "expected a local file destination".into())
}

fn local_destination(destination: &str) -> Result<PathBuf, String> {
    if destination.starts_with("//") || destination.contains([':', '\\']) {
        return Err("reference publication supports only local file paths".into());
    }
    let path = Path::new(destination);
    let name = path
        .file_name()
        .ok_or("expected a local file destination")?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = fs::canonicalize(parent)
        .map_err(|e| format!("cannot resolve destination directory: {e}"))?;
    Ok(parent.join(name))
}

fn run_docs(
    path: &str,
    json: bool,
    destination: Option<&Path>,
    source_links: bool,
) -> Result<ExitCode, String> {
    let report = Project::interface(path)
        .map_err(|_| "cannot resolve the interface for documentation tests; run tessera modules PATH for details")?
        .test_docs();
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?
        );
    } else {
        for case in &report.cases {
            let location = format!("{:?}:{}", case.fence.module, case.line);
            match &case.result {
                ResultKind::Illustration => println!("SKIP {location} (illustration)"),
                ResultKind::Passed => println!("PASS {location}"),
                ResultKind::ExpectedDiagnostic { diagnostic } => {
                    println!("PASS {location} (expected {diagnostic:?})");
                }
                ResultKind::UnexpectedDiagnostic {
                    diagnostic,
                    expected,
                } => {
                    print!("FAIL {location} ({diagnostic:?}");
                    if let Some(expected) = expected {
                        print!("; expected {expected:?}");
                    }
                    println!(")");
                }
                ResultKind::UnexpectedPass { expected } => {
                    println!("FAIL {location} (compiled; expected {expected:?})");
                }
                ResultKind::ExecutionFailed { reason } => {
                    println!("FAIL {location} ({reason})");
                }
            }
        }
        println!(
            "docs: {} passed; {} failed; {} illustrations",
            report.passed, report.failed, report.illustrations
        );
    }
    if let Some(destination) = destination
        && report.failed == 0
    {
        // Reload the interface so an edit during the checks cannot publish the
        // old snapshot as if it described the current project.
        let page = Project::interface(path)?.checked_reference(&report, source_links)?;
        let mut file = tempfile::NamedTempFile::new_in(destination.parent().unwrap())
            .map_err(|e| format!("cannot stage local reference: {e}"))?;
        file.write_all(page.as_bytes())
            .map_err(|e| format!("cannot write local reference: {e}"))?;
        file.persist_noclobber(destination)
            .map_err(|e| format!("cannot publish local reference: {}", e.error))?;
    }
    Ok(if report.failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn run_spec(path: &str, only: Option<&str>, json: bool) -> Result<ExitCode, String> {
    let report = Project::load(path)?.test_spec(only)?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?
        );
    } else {
        let failures = &report.checked_failures;
        println!(
            "{} {}::{} (bounded spec tests)",
            status_label(report.status),
            report.module.display(),
            report.definition
        );
        println!(
            "  {} draws; {} invalid; {} successful returns; {} checked failures; {} admitted inputs with no return (vacuous)",
            report.draws,
            report.invalid_inputs,
            report.successful_returns,
            failures.total(),
            report.vacuous_inputs
        );
        println!(
            "  checked failures: {} arithmetic; {} bounds; {} precondition; {} postcondition; {} predicate evaluation",
            failures.arithmetic,
            failures.bounds,
            failures.precondition,
            failures.postcondition,
            failures.predicate_evaluation
        );
        for guarantee in &report.guarantees {
            println!(
                "  ensures line {}: {} passed; {} violated; {} predicate evaluation failures",
                guarantee.line, guarantee.passed, guarantee.violated, guarantee.predicate_failures
            );
            if let Some(draw) = guarantee.first_failure_draw {
                println!("    first failure at draw {draw} (zero-based)");
            }
        }
    }
    Ok(if report.status == Status::Passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

pub(crate) fn status_label(status: Status) -> &'static str {
    match status {
        Status::Passed => "PASS",
        Status::Failed => "FAIL",
        Status::Inconclusive => "INCONCLUSIVE",
        Status::Unsupported => "UNSUPPORTED",
    }
}

pub(crate) fn identity(id: &TestCaseId) -> String {
    let declaration = match &id.declaration {
        TestDeclarationId::Test(name) => format!("test {name:?}"),
        TestDeclarationId::Table(name) => format!("test {name}"),
        TestDeclarationId::Property(name) => format!("property {name:?}"),
        TestDeclarationId::Bench(name) => format!("bench {name:?}"),
    };
    let row = match &id.row {
        Some(TestRowId::Label(name)) => format!(" [{name:?}]"),
        Some(TestRowId::Ordinal(n)) => format!(" [{n}]"),
        None => String::new(),
    };
    format!("{}::{declaration}{row}", id.module)
}

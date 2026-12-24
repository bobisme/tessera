use std::{env, fs, io, process::ExitCode};
mod assurance_cli;
mod bench_cli;
mod bench_stats;
mod case_cli;
mod ci_evidence;
mod context_cli;
mod coverage_cli;
#[cfg(all(test, target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]
#[path = "../tests/support/fulfillment.rs"]
mod fulfillment;
mod machine_cli;
mod migration_cli;
mod native_cargo;
mod native_cli;
mod native_inventory;
mod native_tests;
mod plan_test_cli;
mod random_cli;
mod replay_cli;
mod restricted;
mod review_cli;
mod roundtrip_cli;
mod service;
mod simulation_cli;
mod terminal;
mod trace_cli;
mod worker;
use terminal::Terminal;
use tessera::modules::has_main;
use tessera::verification::Session;

const CHECK_USAGE: &str = "usage: tessera check (PROGRAM.tes ... | --batch) [--input FILE] [--against REFERENCE.tes] [--find-failure] [--no-lean | --fresh] [--explain-reuse]";

// Read a program or specification with comments removed. Every frontend
// sees the same comment-free text with the author's line numbers intact.
fn read_source(path: &str) -> Result<String, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    tessera::source::strip(&tessera::modules::production_source(&text))
        .map_err(|e| format!("{path}: {e}"))
}

fn load(path: &str) -> Result<tessera::Graph, String> {
    let linked = program_source(path, None, None, false).map_err(|e| e.to_string())?;
    tessera::parse(&linked.source).map_err(|e| linked.diagnostic(e))
}

/// What `check` runs on each program: its label, graph, whether it is the
/// selected entry, its source ID and edition, and a function that turns line
/// numbers in a report into those of the file it was written in.
type CheckedProgram<'a> =
    dyn FnMut(&str, tessera::Graph, bool, blake3::Hash, &'static str, &dyn Fn(&str) -> String) + 'a;

fn check_sources(
    path: &str,
    requested: Option<&str>,
    require_entry: bool,
    check: &mut CheckedProgram,
) -> Result<(), String> {
    use tessera::modules::{Project, Workspace};
    let file = std::path::Path::new(path);
    let package = file.is_dir() || file.ends_with("tessera.toml");
    if package && requested.is_some() {
        return Err("--edition is for standalone sources".into());
    }
    if !package && !Workspace::owns_file(file)? {
        let text = fs::read_to_string(file).map_err(|e| format!("{path}: {e}"))?;
        let text = tessera::modules::production_source(&text);
        if !tessera::modules::has_interface(&text) && !has_main(&text) {
            standalone_warnings(file, &text);
            if tessera::composite::Program::uses_typed_scalars(&text) {
                if require_entry {
                    return Err(format!(
                        "{path}: sample or comparison checking is unsupported for composite graphs"
                    ));
                }
                let program = tessera::composite::Program::parse(&text)
                    .map_err(|e| format!("{path}: {e}"))?;
                for lint in program.scalar_lints() {
                    eprintln!("{path}: {}", lint.replacen(":", ": warning:", 1));
                }
                println!("{path}: type checked; no proof for composite graph");
                return Ok(());
            }
            let graph = tessera::parse(&text).map_err(|e| format!("{path}: {e}"))?;
            warn_confusables(file, &tessera::names::confusables(&text));
            let edition = tessera::modules::supported_edition(
                requested.unwrap_or(tessera::modules::EDITION),
            )?;
            let id = tessera::modules::standalone_source_id(edition, &text);
            check(path, graph, true, id, edition, &str::to_owned);
            return Ok(());
        }
    }
    let project = if package {
        Project::load_package(file)?
    } else {
        Project::load_edition(file, requested)?
    };
    report_warnings(&project);
    check_project(&project, require_entry, check, |note| println!("{note}"))
}

fn check_project(
    project: &tessera::modules::Project,
    require_entry: bool,
    check: &mut CheckedProgram,
    mut note: impl FnMut(&str),
) -> Result<(), String> {
    let mut incomplete = vec![];
    let mut checked_entry = false;
    let mut call_sites = tessera::modules::CallSites::default();
    for (source, resolved) in project.check_order() {
        warn_confusables(source, &resolved.confusables);
        let defs = &resolved.module.definitions;
        let entry = defs.iter().find(|d| d.name.text == "main").or_else(|| {
            if project.workspace.packages[&project.workspace.root]
                .version
                .is_none()
            {
                defs.iter().rfind(|d| !d.is_type_declaration())
            } else {
                None
            }
        });
        for def in defs {
            let label = format!("{}:{}", source.display(), def.name.text);
            let selected =
                source == &project.workspace.entry && entry.is_some_and(|d| d.name == def.name);
            if def.is_type_declaration() {
                project.expanded_alias(source, def)?;
                continue;
            }
            if !selected && !def.is_hole() && project.check_symbolic_helper(source, def)? {
                note(&format!(
                    "{label}: symbolic signature checked; body checked at call sites"
                ));
                continue;
            }
            if !def.is_hole() && !project.provider_helper(source, def)? {
                match project.check_function_helper(source, def, &mut call_sites) {
                    Ok(None) => {}
                    Ok(Some(checked)) => {
                        note(&format!("{label}: {checked}"));
                        continue;
                    }
                    Err(error) => {
                        incomplete.push(format!("{label}: {error}"));
                        continue;
                    }
                }
            }
            if !selected && !def.is_hole() && project.is_row_template(source, def) {
                note(&format!("{label}: record rows checked at call sites"));
                continue;
            }
            // A file without `main` falls back to its last definition, which
            // may be a library helper rather than a runnable entry.
            if (!selected || def.name.text != "main") && project.provider_helper(source, def)? {
                note(&format!(
                    "{label}: provider-backed helper checked at call sites"
                ));
                continue;
            }
            if !selected && !def.is_hole() && project.uses_contextual_origins(source, def) {
                note(&format!(
                    "{label}: scoped origin helper checked at call sites"
                ));
                continue;
            }
            if !selected
                && project
                    .with_expanded_signature(source, def)?
                    .product_input()?
                && !def.is_hole()
            {
                note(&format!(
                    "{label}: structural parameter types checked at call sites"
                ));
                continue;
            }
            if def.is_hole() {
                if def.spec.is_some() {
                    match def
                        .header()
                        .and_then(|header| tessera::specification(&header))
                    {
                        Ok(verdict) => {
                            note(&format!(
                                "{label}: specification {verdict:?}; implementation missing"
                            ));
                        }
                        Err(e) => incomplete.push(format!("{label}: unchecked specification: {e}")),
                    }
                }
                incomplete.push(format!("{label}: unresolved hole"));
                continue;
            }
            let target = tessera::modules::Target {
                module: source.clone(),
                definition: Some(def.name.text.clone()),
            };
            let holes: Vec<_> = project
                .reachable(&target)
                .iter()
                .filter_map(|t| {
                    let d = project.definition(t)?;
                    (d.is_hole() && !project.has_host_provider(t))
                        .then(|| format!("{}:{}", t.module.display(), d.name.text))
                })
                .collect();
            if !holes.is_empty() {
                incomplete.push(format!(
                    "{label}: conditional on {}; body unchecked",
                    holes.join(", ")
                ));
                continue;
            }
            // A selected definition other than `main` is only the last one in
            // the file, which may be a helper too.
            if (!selected
                || !require_entry
                    && (def.constant || def.parameters.as_ref().is_some_and(|p| p.len() != 1)))
                && call_sites.defer(project, source, def)
            {
                continue;
            }
            let linked = project.link_definition(source, def)?;
            if let Some(plan) = linked.ordered_plan()? {
                for lint in plan.lints() {
                    eprintln!("{}", linked.diagnostic(lint.replacen(":", ": warning:", 1)));
                }
                if selected && require_entry {
                    return Err(format!(
                        "{label}: sample or comparison checking requires an explicit host provider"
                    ));
                }
                note(&format!(
                    "{label}: type checked; no proof for provider-backed graph"
                ));
                call_sites.checked(&linked, tessera::modules::Checked::Ordered(&plan));
                continue;
            }
            if linked.requires_linked_scalars()
                || !tessera::report_header(&linked.source)
                    && tessera::composite::Program::uses_extensions(&linked.source)
            {
                let program = linked
                    .composite_program_with_failure()
                    .map_err(|e| format!("{label}: {}", linked.execution_failure(e)))?;
                for lint in program.scalar_lints() {
                    eprintln!("{}", linked.diagnostic(lint.replacen(":", ": warning:", 1)));
                }
                if selected && require_entry {
                    return Err(format!(
                        "{label}: sample or comparison checking is unsupported for composite graphs"
                    ));
                }
                note(&format!(
                    "{label}: type checked; no proof for composite graph"
                ));
                call_sites.checked(&linked, tessera::modules::Checked::Composite(&program));
                continue;
            }
            let graph = tessera::parse(&linked.source)
                .map_err(|e| format!("{label}: {}", linked.diagnostic(e)))?;
            call_sites.checked(&linked, tessera::modules::Checked::Vector(&graph));
            // Only the checked package's own definitions; dependencies are
            // their authors' to declare.
            let own = &project.workspace.packages[&project.workspace.root];
            if def.public
                && source.starts_with(&own.source)
                && let Ok(text) = std::fs::read_to_string(source)
            {
                let found = tessera::lint::checked_hidden_preconditions(
                    project, source, &text, def, &graph,
                );
                for hidden in found {
                    eprintln!(
                        "{}:{}:{}: {}: {}",
                        source.display(),
                        def.name.line + 1,
                        def.name.start + 1,
                        if hidden.declarable { "warning" } else { "note" },
                        tessera::lint::message(&def.name.text, &hidden)
                    );
                }
            }
            checked_entry |= selected;
            check(
                &label,
                graph,
                selected,
                project.verification_id(&target)?,
                resolved.module.edition,
                &|report| linked.original_lines(source, report),
            );
        }
    }
    for (source, _) in project.check_order() {
        for found in project.check_scalar_contracts(source) {
            let (file, name, message) = (source.display(), &found.definition, found.message());
            if found.failed() {
                incomplete.push(format!("{file}:{}: {name}: {message}", found.line));
            } else {
                note(&format!("{file}:{name}: {message}"));
            }
        }
    }
    for helper in call_sites.finish() {
        use tessera::modules::{HelperOutcome, unchecked_helper};
        let file = helper.target.module.display();
        let name = helper.target.definition.as_deref().unwrap_or_default();
        match &helper.outcome {
            HelperOutcome::Checked => note(&format!("{file}:{name}: checked at call sites")),
            HelperOutcome::Unchecked => eprintln!(
                "{file}:{}: warning: {}",
                helper.line,
                unchecked_helper(&helper)
            ),
            HelperOutcome::Failed(error) => incomplete.push(format!("{file}:{name}: {error}")),
        }
    }
    if !incomplete.is_empty() {
        return Err(incomplete.join("\n"));
    }
    if require_entry && !checked_entry {
        return Err(format!(
            "{}: no checkable entry for requested operation",
            project.workspace.entry.display()
        ));
    }
    Ok(())
}

fn warn_confusables(file: &std::path::Path, warnings: &[(tessera::names::Span, String)]) {
    for (span, message) in warnings {
        eprintln!(
            "{}:{}:{}: warning: {message}",
            file.display(),
            span.line + 1,
            span.start + 1
        );
    }
}

fn check(args: &[String]) -> Result<(), String> {
    let mut args = args.to_vec();
    let edition = take_edition(&mut args)?;
    let mut files = Vec::new();
    let mut batch = false;
    let mut proof = true;
    let mut explain = false;
    let mut fresh = false;
    let mut find_failure = false;
    let mut input = None;
    let mut reference = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--batch" => batch = true,
            "--locked" | "--offline" => {}
            "--no-lean" => proof = false,
            "--explain-reuse" => explain = true,
            "--fresh" if !fresh => fresh = true,
            "--find-failure" => find_failure = true,
            "--input" if input.is_none() => input = Some(args.next().ok_or(CHECK_USAGE)?),
            "--against" if reference.is_none() => {
                reference = Some(args.next().ok_or(CHECK_USAGE)?.as_str())
            }
            path if !path.starts_with('-') => files.push(path.to_owned()),
            _ => return Err(CHECK_USAGE.into()),
        }
    }
    if batch != files.is_empty()
        || (batch && input.is_some_and(|s| s == "-"))
        || ((explain || fresh) && !proof)
    {
        return Err(CHECK_USAGE.into());
    }
    let fixed_input = if !batch {
        input.map(|s| read_input(s)).transpose()?
    } else {
        None
    };
    let mut session = Session::new(worker::LeanBackend::persistent(fresh));
    let mut failures = 0;
    let ui = Terminal::stdout();
    let mut one = |path: &str| {
        // A batch is a sequence of independent snapshots. Reload the
        // comparison program and sample as well as the selected source.
        let auxiliary = || -> Result<_, String> {
            let sample = if batch {
                input.map(|s| read_input(s)).transpose()?
            } else {
                None
            };
            Ok((reference.map(load).transpose()?, sample))
        };
        let (reference, sample) = match auxiliary() {
            Ok(pair) => pair,
            Err(e) => {
                terminal::error(&e);
                ui.status(true);
                failures += 1;
                return;
            }
        };
        let input = sample.as_ref().or(fixed_input.as_ref());
        let result = check_sources(
            path,
            edition,
            input.is_some() || reference.is_some() || find_failure,
            &mut |path, graph, selected, source_id, edition, original| {
                ui.file(path);
                let mut analysis = graph.analyze();
                for text in analysis.guards.iter_mut().chain(&mut analysis.contracts) {
                    *text = original(text);
                }
                ui.analysis(&graph, &analysis);
                let mut failed =
                    analysis.safety == tessera::Safety::Impossible || analysis.unresolved > 0;
                if selected && find_failure {
                    match graph.find_failure() {
                        Ok(message) => ui.success(&message),
                        Err(message) => {
                            ui.failure(&original(&message));
                            failed = true;
                        }
                    }
                }
                if selected && let Some(xs) = input {
                    match graph.run_output(xs.clone(), false) {
                        Ok(value) => ui.sample(&value),
                        Err(e) => {
                            ui.failure(&original(&format!("Sample failed: {e}")));
                            failed = true;
                        }
                    }
                }
                if selected && let Some(other) = &reference {
                    match graph.compare(other, input.map(Vec::as_slice)) {
                        Ok(message) => ui.success(&message),
                        Err(e) => {
                            ui.failure(&e);
                            failed = true;
                        }
                    }
                }
                let eligible = !graph.obligations().is_empty();
                if !eligible && graph.contract_sites().is_empty() {
                    ui.note("Lean: no eligible prefix obligations.");
                } else if eligible {
                    println!("{}", ui.plan(&graph));
                }
                if proof {
                    match session.check_source_edition(&graph, source_id, edition) {
                        Ok(report) => {
                            ui.contract_proofs(&report);
                            if eligible {
                                let reused = report
                                    .receipts
                                    .iter()
                                    .filter(|r| {
                                        (r.issued_on != report.revision || r.cached_id.is_some())
                                            && !r.claim.is_contract()
                                    })
                                    .count();
                                let disk = report
                                    .receipts
                                    .iter()
                                    .filter(|r| !r.claim.is_contract() && r.cached_id.is_some())
                                    .count();
                                let action = if disk > 0 {
                                    format!("confirmed ({disk} backed by disk receipts)")
                                } else {
                                    "checked".into()
                                };
                                ui.success(&format!(
                            "Lean: {action} ordered prefixes and strict failure (list model only; {reused} reused)."
                        ));
                            }
                            if explain {
                                ui.reuse(&report);
                            }
                        }
                        Err(e) => {
                            ui.failure(&format!(
                        "Lean: unconfirmed ({e}). Requires Lean 4.36.0; use --no-lean to skip."
                    ));
                            session = Session::new(worker::LeanBackend::persistent(fresh));
                            failed = true;
                        }
                    }
                } else if eligible || !graph.contract_sites().is_empty() {
                    ui.note("Lean: skipped (--no-lean).");
                }
                failures += usize::from(failed);
                ui.status(failed);
            },
        );
        if let Err(e) = result {
            terminal::error(&e);
            ui.status(true);
            failures += 1;
        }
    };
    if batch {
        for line in io::stdin().lines() {
            let path = line.map_err(|e| e.to_string())?;
            if !path.is_empty() {
                one(&path);
            }
        }
    } else {
        for path in files {
            one(&path);
        }
    }
    if failures == 0 {
        Ok(())
    } else {
        Err(format!("{failures} program(s) failed checking"))
    }
}

fn read_text(path: &str) -> Result<String, String> {
    if path == "-" {
        io::read_to_string(io::stdin())
            .map_err(|e| format!("{path}: {e}"))
            .and_then(|t| tessera::source::strip(&t).map_err(|e| format!("{path}: {e}")))
    } else {
        read_source(path)
    }
}

fn discover(dir: &str) -> Result<(usize, tessera::Discovery), String> {
    let mut paths = vec![];
    let context = |e: io::Error| format!("{dir}: {e}");
    for file in fs::read_dir(dir).map_err(context)? {
        let file = file.map_err(context)?;
        if file.path().extension().is_some_and(|ext| ext == "tes")
            && file.file_type().map_err(context)?.is_file()
        {
            paths.push(file.path());
        }
    }
    paths.sort();
    if paths.is_empty() {
        return Err(format!("{dir}: no .tes programs found"));
    }
    let mut graphs = std::collections::BTreeMap::new();
    for path in paths {
        let project = tessera::modules::Project::interface(&path)?;
        for target in project.public_definitions() {
            if project.definition(&target).is_some_and(|d| d.is_hole())
                || graphs.contains_key(&target)
            {
                continue;
            }
            let graph = project.learning_graph(&target)?;
            graphs.insert(target, graph);
        }
    }
    let graphs: Vec<_> = graphs.into_values().collect();
    if graphs.is_empty() {
        return Err(format!("{dir}: no implemented public definitions"));
    }
    Ok((
        graphs.len(),
        tessera::learn(&graphs).map_err(|e| format!("{dir}: {e}"))?,
    ))
}

fn learn(args: &[String]) -> Result<ExitCode, String> {
    const USAGE: &str =
        "usage: tessera learn DIR [--source NAME | --lean NAME] [--no-lean | --fresh]";
    let mut fresh = false;
    let mut emit_lean = false;
    let mut args = args.iter();
    let (mut dir, mut selected, mut proof) = (None, None, true);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--no-lean" if proof && !fresh => proof = false,
            "--fresh" if proof && !fresh => fresh = true,
            "--source" | "--lean" if selected.is_none() => {
                emit_lean = arg == "--lean";
                selected = Some(args.next().ok_or(USAGE)?);
            }
            path if dir.is_none() && !path.starts_with('-') => dir = Some(path),
            _ => return Err(USAGE.into()),
        }
    }
    let dir = dir.ok_or(USAGE)?;
    let (count, d) = discover(dir)?;
    let selected = selected
        .map(|name| {
            d.helpers
                .iter()
                .find(|h| h.name == *name)
                .ok_or_else(|| format!("{dir}: no learned helper named {name}"))
        })
        .transpose()?;
    let library = d.library()?;
    if emit_lean {
        if !proof || fresh {
            return Err(USAGE.into());
        }
        let h = selected.ok_or(USAGE)?;
        let site = library
            .contract_sites()
            .into_iter()
            .find(|c| c.name == h.name)
            .ok_or_else(|| format!("{}: no matching universal theorem", h.name))?;
        // Like plan --lean, print the obligation without starting a worker.
        let name = format!("{}_contract", h.name);
        let declaration = tessera::verification::lean::example(site.claim).replacen(
            "example ",
            &format!("theorem {name} "),
            1,
        );
        println!("import StableTop\nopen StableTop\n\n{declaration}\n\n#print axioms {name}");
        return Ok(ExitCode::SUCCESS);
    }
    let report = if proof {
        Some(
            Session::new(worker::LeanBackend::persistent(fresh))
                .certify(&library)
                .map_err(|e| {
                    format!("Lean: unconfirmed ({e}). Requires Lean 4.36.0; use --no-lean to skip.")
                })?,
        )
    } else {
        None
    };
    if let Some(h) = selected {
        println!("{}", h.source);
    } else {
        let ui = Terminal::stdout();
        ui.file(dir);
        ui.discovery(count, &d);
        if let Some(report) = report {
            ui.contract_proofs(&report);
            for h in &d.helpers {
                if !h.quotas.is_empty() && !report.contracts.iter().any(|s| s.name == h.name) {
                    ui.note(&format!(
                        "{}: no matching universal theorem; checked by inference only.",
                        h.name
                    ));
                }
            }
        } else {
            ui.note("Lean: skipped (--no-lean).");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn take_edition(args: &mut Vec<String>) -> Result<Option<&'static str>, String> {
    let Some(i) = args.iter().position(|arg| arg == "--edition") else {
        return Ok(None);
    };
    args.remove(i);
    if args.get(i).is_none_or(|s| s.starts_with('-')) || args.iter().any(|s| s == "--edition") {
        return Err("expected one --edition VERSION".into());
    }
    tessera::modules::supported_edition(&args.remove(i)).map(Some)
}

fn take_only(args: &mut Vec<String>) -> Result<Option<String>, String> {
    let Some(i) = args.iter().position(|a| a == "--only") else {
        return Ok(None);
    };
    args.remove(i);
    if args
        .get(i)
        .is_none_or(|a| a.is_empty() || a.starts_with('-'))
        || args.iter().any(|a| a == "--only")
    {
        return Err("expected one --only NAME".into());
    }
    Ok(Some(args.remove(i)))
}

fn selected_header(
    path: &str,
    only: Option<&str>,
    repair: bool,
    requested: Option<&str>,
) -> Result<String, String> {
    let edition = tessera::modules::source_edition(path.as_ref(), requested)?;
    let text = read_text(path)?;
    let module = tessera::modules::parse_edition(path, &text, edition)?;
    let def = module
        .select_spec(only, false)
        .map_err(|e| format!("{path}: {e}"))?;
    if repair && !def.is_hole() && path != "-" {
        return Ok(tessera::modules::Project::load(path)?
            .link_entry(Some(&def.name.text), false)?
            .source);
    }
    def.header().map_err(|e| format!("{path}: {e}"))
}

fn synth(args: &[String]) -> Result<ExitCode, String> {
    let mut args = args.to_vec();
    let requested = take_edition(&mut args)?;
    let only = take_only(&mut args)?;
    const USAGE: &str = "usage: tessera synth FILE.tes|- [--only NAME] [--write] [--learn DIR] [--use NAME=FILE]... [--enumerate | --no-joint] [--source] [--input FILE|-] [--no-lean | --fresh] [--certify | --certificate] [--branch-proofs]";
    let mut branches = false;
    let mut write = false;
    let mut certify = false;
    let mut export = false;
    let mut fresh = false;
    let mut corpus = None;
    let mut imports = vec![];
    let mut path = None;
    let mut sample = None;
    let mut raw = false;
    let mut enumerate = false;
    let mut local = false;
    let mut proof = true;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--source" if !raw => raw = true,
            "--write" if !write => write = true,
            "--certify" if !certify => certify = true,
            "--branch-proofs" if !branches => branches = true,
            "--certificate" if !export => export = true,
            "--enumerate" if !enumerate && !local => enumerate = true,
            "--no-joint" if !local && !enumerate => local = true,
            "--learn" if corpus.is_none() => corpus = Some(args.next().ok_or(USAGE)?),
            "--use" => {
                let (name, file) = args.next().and_then(|a| a.split_once('=')).ok_or(USAGE)?;
                if file == "-" || file.is_empty() {
                    return Err(USAGE.into());
                }
                imports.push((name, file));
            }
            "--no-lean" if proof && !fresh => proof = false,
            "--fresh" if proof && !fresh => fresh = true,
            "--input" if sample.is_none() => sample = Some(args.next().ok_or(USAGE)?.as_str()),
            file if path.is_none() && (file == "-" || !file.starts_with('-')) => path = Some(file),
            _ => return Err(USAGE.into()),
        }
    }
    let path = path.ok_or(USAGE)?;
    let edition = tessera::modules::source_edition(path.as_ref(), requested)?;
    if (path == "-" && sample == Some("-"))
        || (certify && !proof)
        || (branches && !certify && !export)
        || (export && (raw || certify || fresh || !proof || sample.is_some()))
    {
        return Err(USAGE.into());
    }
    let mut library = match corpus {
        Some(dir) => discover(dir)?.1.library()?,
        None => tessera::Library::default(),
    };
    let mut stages = vec![];
    for (name, file) in imports {
        let path = std::path::Path::new(file);
        if path.extension().is_some_and(|ext| ext == "template") {
            let source = read_text(file)?;
            if !source.contains("(k, xs)") {
                return Err(format!("{file}: expected a learned template"));
            }
            stages.push((
                path.canonicalize().map_err(|e| format!("{file}: {e}"))?,
                name,
                file,
                source,
            ));
            continue;
        }
        let project = tessera::modules::Project::interface(path)?;
        let exports = project.public_definitions();
        if exports.len() != 1 {
            return Err(format!(
                "{file}: --use requires exactly one public definition; found {}",
                exports.len()
            ));
        }
        let target = exports.into_iter().next().unwrap();
        let def = project
            .definition(&target)
            .ok_or("missing exported helper")?;
        let linked = project.link_definition(&target.module, def)?;
        stages.push((target.module, name, file, linked.source));
    }
    stages.sort();
    for (_, name, file, source) in stages {
        library
            .add(name, &source)
            .map_err(|e| format!("{name} ({file}): {e}"))?;
    }
    let snapshot = if write {
        if path == "-" || export || !std::path::Path::new(path).is_file() || !path.ends_with(".tes")
        {
            return Err(
                "--write requires a .tes source file and cannot export a certificate".into(),
            );
        }
        Some(fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?)
    } else {
        None
    };
    let text = match &snapshot {
        Some(s) => s.clone(),
        None => read_text(path)?,
    };
    let module = tessera::modules::parse_edition(path, &text, edition)?;
    let selected = module.select_spec(only.as_deref(), true)?;
    let header = selected.header()?;
    let s = if local {
        library.local(&header)
    } else if enumerate {
        library.enumerate(&header)
    } else {
        library.synthesize(&header)
    }
    .map_err(|e| format!("{path}: {e}"))?;
    let s = selected.fit_candidate(s)?;
    if branches && (s.graph.is_report() || s.graph.is_quantile()) {
        return Err("branch proofs require a selection".into());
    }
    if export {
        let script = if branches {
            s.graph.incremental_certificate()?
        } else {
            s.graph.checked_certificate()?
        };
        println!("import StableTop\n{script}#print axioms tesseraProof1");
        return Ok(ExitCode::SUCCESS);
    }
    let output = sample
        .map(|file| s.graph.run_output(read_input(file)?, false))
        .transpose()
        .map_err(|e| format!("Sample failed: {e}"))?;
    let mut backend = worker::LeanBackend::persistent(fresh);
    let reuse = if certify {
        let checked = if branches {
            backend.certify_selection(&s.graph).map(Some)
        } else {
            backend.verify_contract(&s.graph).map(|()| None)
        };
        checked.map_err(|e| {
            if s.graph.is_report() {
                format!("Report certificate unconfirmed: {e}")
            } else {
                format!("Selection certificate unconfirmed: {e}")
            }
        })?
    } else {
        None
    };
    let report = if proof {
        Some(Session::new(backend).check(&s.graph).map_err(|e| {
            format!("Lean: unconfirmed ({e}). Requires Lean 4.36.0; use --no-lean to skip.")
        })?)
    } else {
        None
    };
    // Keep stdout empty on failure, including a missing requested checker.
    if let Some(text) = snapshot {
        tessera::modules::write_candidate(path.as_ref(), &text, only.as_deref(), &s)?;
    }
    if raw {
        println!("{}", s.source);
    } else {
        let ui = Terminal::stdout();
        ui.file(if path == "-" { "stdin" } else { path });
        ui.synthesis(&s, report.as_ref());
        if certify && s.graph.is_quantile() {
            ui.success("Lean 4.36.0 certified membership, both count bounds and uniqueness on every nonempty input (list model).");
        } else if certify && s.graph.is_report() {
            ui.success("Lean 4.36.0 certified ordered report values or arithmetic failure for all admitted inputs (list model).");
        } else if certify {
            ui.success("Lean 4.36.0 certified optimized execution and every output promise for all admitted inputs (list model).");
        }
        if let Some((hits, total)) = reuse {
            ui.note(&format!("Selection proofs reused: {hits}/{total}. Lean rechecked the proof terms and graph connections."));
        }
        if let Some(result) = output {
            ui.sample(&result);
        }
    }
    Ok(ExitCode::SUCCESS)
}

const SPEC_USAGE: &str = "usage: tessera spec FILE.tes|- [--only NAME] [--repair | --json [(--field NAME | --select EXPR) [--input FILE|-]] | --adequacy [--account PARAM:FIELD] [--allow CAPABILITY]...]";

fn spec_adequacy(
    args: Vec<String>,
    only: Option<&str>,
    requested: Option<&str>,
) -> Result<ExitCode, String> {
    let mut account = None;
    let mut allow = vec![];
    let mut path = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--json" => {} // Adequacy always emits JSON.
            "--account" if account.is_none() => {
                account = Some(args.next().ok_or(SPEC_USAGE)?);
            }
            "--allow" => allow.push(args.next().ok_or(SPEC_USAGE)?),
            _ if !arg.starts_with("--") && path.is_none() => path = Some(arg),
            _ => return Err(SPEC_USAGE.into()),
        }
    }
    let account = account
        .as_deref()
        .map(|value| {
            value
                .split_once(':')
                .filter(|(parameter, field)| !parameter.is_empty() && !field.is_empty())
                .ok_or("--account expects PARAM:FIELD")
        })
        .transpose()?;
    let path = path.ok_or(SPEC_USAGE)?;
    let project = if path == "-" {
        tessera::modules::source_edition(path.as_ref(), requested)?;
        tessera::modules::Project::from_stdin(read_text(&path)?)?
    } else {
        tessera::modules::Project::load_edition(&path, requested)?
    };
    let report = project.spec_adequacy(only, account, &allow)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
    );
    Ok(ExitCode::SUCCESS)
}

fn completions(args: &[String]) -> Result<ExitCode, String> {
    const USAGE: &str =
        "usage: tessera completions FILE.tes|- --only CALLER --select FIELD --input FILE|-";
    if args == ["--help"] {
        println!("{USAGE}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut args = args.to_vec();
    let only = take_only(&mut args)?.ok_or(USAGE)?;
    let [path, select, field, input_flag, input] = args.as_slice() else {
        return Err(USAGE.into());
    };
    if select != "--select" || input_flag != "--input" || path == "-" && input == "-" {
        return Err(USAGE.into());
    }
    let project = if path == "-" {
        tessera::modules::Project::from_stdin(read_text(path)?)?
    } else {
        tessera::modules::Project::load(path)?
    };
    let report = project.analyze_completions(&only, field, &read_input(input)?)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
    );
    Ok(ExitCode::SUCCESS)
}

fn spec_json(
    path: &str,
    only: Option<&str>,
    field: Option<&str>,
    selection: Option<&str>,
    input: Option<&[i64]>,
    requested: Option<&str>,
) -> Result<ExitCode, String> {
    use tessera::{ClaimStatus, modules::Project};
    let edition = tessera::modules::source_edition(path.as_ref(), requested)?;
    let text = read_text(path)?;
    let module = tessera::modules::parse_edition(path, &text, edition)?;
    let def = module
        .select_spec(only, false)
        .map_err(|e| format!("{path}: {e}"))?;
    let mut claims = if let Some(selection) = selection.or(field.filter(|_| input.is_some())) {
        def.determination_claims(selection, input)
    } else {
        def.specification_claims(field)
    }
    .map_err(|e| format!("{path}: {e}"))?;
    def.check_specification_implementation(&mut claims, || {
        if path == "-" {
            Project::from_stdin(text)
        } else {
            Project::load(path)
        }
    });
    let mut report = serde_json::to_value(&claims).map_err(|e| e.to_string())?;
    report["edition"] = edition.into();
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
    );
    let proved = if input.is_some() {
        claims.determination.status == ClaimStatus::Proved
    } else {
        claims.complete()
    };
    Ok(if proved {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn spec(args: &[String]) -> Result<ExitCode, String> {
    if args == ["--help"] {
        println!("{SPEC_USAGE}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut args = args.to_vec();
    let requested = take_edition(&mut args)?;
    let only = take_only(&mut args)?;
    if let Some(i) = args.iter().position(|a| a == "--adequacy") {
        args.remove(i);
        return spec_adequacy(args, only.as_deref(), requested);
    }
    if let Some(i) = args.iter().position(|a| a == "--json") {
        args.remove(i);
        let mut option = |flag: &str| -> Result<Option<String>, String> {
            if let Some(i) = args.iter().position(|a| a == flag) {
                args.remove(i);
                if args.get(i).is_none_or(|s| {
                    s.is_empty() || s.starts_with('-') && !(flag == "--input" && s == "-")
                }) {
                    return Err(SPEC_USAGE.into());
                }
                return Ok(Some(args.remove(i)));
            }
            Ok(None)
        };
        let field = option("--field")?;
        let selection = option("--select")?;
        let input = option("--input")?;
        let [path] = args.as_slice() else {
            return Err(SPEC_USAGE.into());
        };
        if path.starts_with("--")
            || field.is_some() && selection.is_some()
            || input.is_some() && field.is_none() && selection.is_none()
            || path == "-" && input.as_deref() == Some("-")
        {
            return Err(SPEC_USAGE.into());
        }
        let input = input.as_deref().map(read_input).transpose()?;
        return spec_json(
            path,
            only.as_deref(),
            field.as_deref(),
            selection.as_deref(),
            input.as_deref(),
            requested,
        );
    }
    let (path, repair) = match args.as_slice() {
        [path] if path != "--repair" => (path, false),
        [flag, path] if flag == "--repair" => (path, true),
        [path, flag] if flag == "--repair" => (path, true),
        _ => return Err(SPEC_USAGE.into()),
    };
    let source = selected_header(path, only.as_deref(), repair, requested)?;
    let (verdict, options) = if repair {
        tessera::repair(&source)
    } else {
        tessera::specification(&source).map(|v| (v, vec![]))
    }
    .map_err(|e| format!("{path}: {e}"))?;
    let ui = Terminal::stdout();
    ui.file(if path == "-" { "stdin" } else { path });
    ui.specification(&verdict);
    if repair && matches!(verdict, tessera::Specification::Ambiguous { .. }) {
        ui.repairs(&options);
    }
    Ok(
        if matches!(
            verdict,
            tessera::Specification::Complete(_) | tessera::Specification::Report
        ) {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        },
    )
}

fn build_native(
    args: &[String],
    only: Option<&str>,
    requested: Option<&str>,
    json_failure: bool,
) -> Result<String, tessera::ExecutionFailure> {
    use tessera::ExecutionFailure;
    let mut args = args.to_vec();
    let native_options = native_cli::Options::take(&mut args)?;
    let inventory = args
        .iter()
        .position(|arg| arg == "--dependency-inventory")
        .map(|i| args.remove(i))
        .is_some();
    let require_first_failure = args
        .iter()
        .position(|arg| arg == "--require-first-failure")
        .map(|i| args.remove(i))
        .is_some();
    let grouped_training = build_option(&mut args, "--grouped-training")?;
    let numerical_policy = build_option(&mut args, "--numerical-policy")?;
    let build_profile = build_option(&mut args, "--profile")?;
    let workflow = build_option(&mut args, "--workflow")?;
    let schema_version = build_option(&mut args, "--schema-version")?;
    let target = if let Some(i) = args.iter().position(|a| a == "--target") {
        if i + 1 >= args.len() {
            return Err("missing target".into());
        }
        args.remove(i);
        args.remove(i)
    } else {
        "cpu".to_string()
    };
    let args = args.as_slice();
    let (args, train_input) = match args {
        [args @ .., flag, input] if flag == "--train" => (args, Some(input)),
        _ => (args, None),
    };
    let [_, source, flag, dest] = args else {
        return Err(
            "usage: tessera build PROGRAM.tes -o OUTPUT [--backend rust|cranelift|llvm] [--runtime-dir DIR --runtime-requirement FILE] [--linker auto|mold|system|builtin] [--native-fusion|--native-snapshots|--native-effects|--native-tasks] [--dump-ssa FILE] [--build-timings] [--profile production|simulation|replay|durable] [--workflow NAME --schema-version VERSION] [--dependency-inventory] [--require-first-failure] [--train INPUT | --grouped-training CONFIG --numerical-policy cpu-grouped-v1]"
                .into(),
        );
    };
    if flag != "-o" {
        return Err("expected -o OUTPUT".into());
    }
    let unsupported = |message| ExecutionFailure::unsupported_target("build", &target, message);
    if !matches!(target.as_str(), "cpu" | "cuda" | "cuda-tree" | "cublas") {
        return Err(unsupported(format!("unknown build target: {target}")));
    }
    let durable = if build_profile.as_deref() == Some("durable") {
        if target != "cpu"
            || !cfg!(all(
                target_os = "linux",
                target_env = "gnu",
                target_arch = "x86_64"
            ))
            || train_input.is_some()
            || grouped_training.is_some()
        {
            return Err(unsupported(
                "durable execution requires an x86-64 GNU/Linux CPU build without training".into(),
            ));
        }
        let name = workflow
            .filter(|name| !name.trim().is_empty() && name.trim() == name)
            .ok_or("durable builds require --workflow NAME")?;
        let version = schema_version
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|&v| v > 0)
            .ok_or("durable builds require a positive --schema-version VERSION")?;
        Some((name, version))
    } else {
        if workflow.is_some() || schema_version.is_some() {
            return Err("--workflow and --schema-version require --profile durable".into());
        }
        None
    };
    let simulation = match build_profile.as_deref() {
        None | Some("production" | "durable") => None,
        Some("simulation") => Some(false),
        Some("replay") => Some(true),
        Some(profile) => return Err(unsupported(format!("unknown build profile: {profile}"))),
    };
    if simulation.is_some()
        && (target != "cpu" || train_input.is_some() || grouped_training.is_some())
    {
        return Err(unsupported(
            "simulation and replay profiles require CPU and cannot be combined with training"
                .into(),
        ));
    }
    if grouped_training.is_some() {
        if target != "cpu" || train_input.is_some() {
            return Err(unsupported(
                "--grouped-training requires CPU and cannot be combined with --train".into(),
            ));
        }
        if numerical_policy.as_deref() != Some("cpu-grouped-v1") {
            return Err(unsupported(
                "--grouped-training requires --numerical-policy cpu-grouped-v1".into(),
            ));
        }
    } else if numerical_policy.is_some() {
        return Err(unsupported(
            "--numerical-policy requires --grouped-training".into(),
        ));
    }
    if inventory && (target != "cpu" || !cfg!(target_os = "linux")) {
        return Err(unsupported(
            "--dependency-inventory requires a Linux CPU ELF build".into(),
        ));
    }
    if require_first_failure && target != "cpu" {
        return Err(unsupported(format!(
            "target {target} cannot guarantee the first checked failure in source and logical index order; use --target cpu"
        )));
    }
    if let Some(backend) = native_options.backend {
        if target != "cpu"
            || durable.is_some()
            || simulation.is_some()
            || train_input.is_some()
            || grouped_training.is_some()
        {
            return Err(unsupported(format!(
                "--backend {} requires a production CPU build without training",
                backend.name()
            )));
        }
        backend.check()?;
    }
    let start = std::time::Instant::now();
    let linked = program_source(source, only, requested, json_failure)?;
    let source_time = start.elapsed();
    if native_options.backend.is_some() {
        return native_options.build(&linked, source, dest, inventory, source_time);
    }
    let start = std::time::Instant::now();
    let ordered = if durable.is_some() {
        Some(linked.scalar_plan().map_err(|message| {
            ExecutionFailure::unsupported_target("build", "cpu-durable", message)
        })?)
    } else if simulation.is_some() {
        Some(linked.scalar_plan().map_err(|message| {
            ExecutionFailure::unsupported_target("build", "cpu-simulation", message)
        })?)
    } else {
        linked.ordered_plan()?
    };
    let graph = if ordered.is_none() {
        Some(
            linked
                .composite_program_with_failure()
                .map_err(|e| linked.execution_failure(e))?,
        )
    } else {
        None
    };
    let (code, components) = if let Some(plan) = ordered {
        if target != "cpu" {
            let operation = plan.first_intrinsic();
            return Err(ExecutionFailure::unsupported_target(
                operation,
                &target,
                format!("{operation} requires a CPU target"),
            ));
        }
        if train_input.is_some() || grouped_training.is_some() {
            return Err(unsupported(
                "training does not support ordered CPU builds".into(),
            ));
        }
        let artifact = if let Some((workflow, version)) = durable {
            let mut artifact = plan.durable_cpu_artifact(&workflow, version)?;
            artifact.include_sqlite_journal();
            artifact.runtime_components.insert("automatic_recovery");
            artifact.rust.push_str("\nmod durable_driver {\n");
            artifact
                .rust
                .push_str(include_str!("durable/native_driver.rs"));
            artifact
                .rust
                .push_str("\n}\nfn main() -> std::process::ExitCode { durable_driver::main() }\n");
            artifact
        } else if let Some(replay_only) = simulation {
            plan.simulation_artifact(replay_only)?
        } else {
            plan.cpu_artifact()?
        };
        (artifact.rust, artifact.runtime_components)
    } else if let Some(config) = grouped_training {
        let config = fs::read_to_string(&config).map_err(|e| format!("{config}: {e}"))?;
        let artifact = graph
            .expect("pure graph")
            .linked_cpu_training_artifact(&config, &linked)
            .map_err(|e| linked.execution_failure(e))?;
        (artifact.rust, artifact.runtime_components)
    } else if target != "cpu" {
        let graph = graph.expect("pure graph");
        if train_input.is_some() {
            return Err(unsupported("--train supports only CPU builds".into()));
        }
        (
            graph
                .gpu_rust_with_failure(&target)
                .map_err(|e| linked.execution_failure(e))?,
            Default::default(),
        )
    } else {
        use tessera::composite::{NativePlan, Program};
        let graph = graph.expect("pure graph");
        let plan = if let Some(file) = train_input {
            if graph.scalar_inputs() {
                return Err("training does not support scalar signatures".into());
            }
            if graph.real_inputs() {
                return Err("training requires integer inputs".into());
            }
            let xs = read_input(file)?;
            let plan = Program::train(&[(&graph, &xs)])?[0];
            if !json_failure {
                eprintln!("Selected {plan:?} for {} training elements", xs.len());
            }
            plan
        } else {
            NativePlan::Auto
        };
        let artifact = graph.linked_cpu_artifact(plan, &linked);
        // Scalar lowering rejects interpreter-only operations before emitting Rust.
        let artifact = if graph.scalar_inputs() {
            artifact.map_err(unsupported)?
        } else {
            artifact?
        };
        (artifact.rust, artifact.runtime_components)
    };
    let dest = std::path::Path::new(dest);
    let lower_time = start.elapsed();
    let start = std::time::Instant::now();
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    let work = tempfile::tempdir_in(parent).map_err(|e| e.to_string())?;
    let bin = native_cargo::program(work.path(), &code, &components, simulation.is_some())?;
    let compile_time = start.elapsed();
    let start = std::time::Instant::now();
    let output = if inventory {
        native_inventory::report(
            &bin,
            dest,
            &components,
            numerical_policy.as_deref(),
            build_profile.as_deref(),
        )?
    } else {
        format!("Built {}", dest.display())
    };
    // Publish only the finished, inspected binary. Never overwrite an existing file.
    fs::hard_link(&bin, dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    if native_options.timings {
        native_cli::timings(
            "rust",
            &[
                ("source", source_time),
                ("lower", lower_time),
                ("compile", compile_time),
                ("inspect_publish", start.elapsed()),
            ],
        );
    }
    Ok(output)
}

fn build_option(args: &mut Vec<String>, flag: &str) -> Result<Option<String>, String> {
    let Some(i) = args.iter().position(|arg| arg == flag) else {
        return Ok(None);
    };
    args.remove(i);
    if args
        .get(i)
        .is_none_or(|arg| arg.is_empty() || arg.starts_with('-'))
    {
        return Err(format!("expected a value after {flag}"));
    }
    let value = args.remove(i);
    if args.iter().any(|arg| arg == flag) {
        return Err(format!("duplicate {flag}"));
    }
    Ok(Some(value))
}

const REFERENCE_USAGE: &str =
    "tessera reference PATH [--expanded] [--evidence REPORT.json] [--grant-source-links]";
const MODULE_REPORT_USAGE: &str =
    "usage: tessera (modules|effects) PATH [--json] | tessera exports PATH [--json] [--expanded]";

fn module_report(args: &[String], requested: Option<&str>) -> Result<String, String> {
    use tessera::modules::Project;
    let interface = matches!(args[0].as_str(), "exports" | "reference");
    let reference = args[0] == "reference";
    let mut json = false;
    let mut expanded = false;
    let mut evidence = None;
    let mut source_links = false;
    let mut flags = args[2..].iter();
    while let Some(flag) = flags.next() {
        match flag.as_str() {
            "--json" if !json && !reference => json = true,
            "--expanded" if !expanded && interface => expanded = true,
            "--grant-source-links" if reference && !source_links => source_links = true,
            "--evidence" if reference && evidence.is_none() => {
                evidence = Some(
                    flags
                        .next()
                        .filter(|arg| !arg.starts_with('-') && !arg.is_empty())
                        .ok_or("expected a local doc report after --evidence")?,
                );
            }
            _ => return Err(format!("{MODULE_REPORT_USAGE} | {REFERENCE_USAGE}")),
        }
    }
    let mut project = if interface && requested.is_none() {
        Project::interface(&args[1])?
    } else {
        Project::load_edition(&args[1], requested)?
    };
    report_warnings(&project);
    let entry = &project.workspace.entry;
    if reference {
        use std::{io::Read, path::Path};
        use tessera::modules::reference::{MAX_PAGE_BYTES, Options};
        let report = evidence
            .map(|path| {
                if !Path::new(path).is_file() {
                    return Err("expected a local regular file for doc evidence".to_owned());
                }
                let mut bytes = Vec::new();
                fs::File::open(path)
                    .and_then(|file| file.take(MAX_PAGE_BYTES as u64 + 1).read_to_end(&mut bytes))
                    .map_err(|e| format!("cannot read doc evidence: {e}"))?;
                if bytes.len() > MAX_PAGE_BYTES {
                    return Err("doc evidence exceeds 8 MiB".into());
                }
                serde_json::from_slice(&bytes).map_err(|_| "invalid doc evidence report".into())
            })
            .transpose()?;
        return project.render_reference(
            entry,
            Options {
                expanded,
                evidence: report.as_ref(),
                source_links,
            },
        );
    }
    if args[0] == "exports" {
        let items = project.public_interface(entry, expanded)?;
        return if json {
            serde_json::to_string_pretty(&items).map_err(|e| e.to_string())
        } else {
            Ok(items
                .iter()
                .map(|item| item.text())
                .collect::<Vec<_>>()
                .join("\n\n"))
        };
    }
    if args[0] == "modules" {
        project.load_whole_std()?;
        if json {
            return serde_json::to_string_pretty(&project).map_err(|e| e.to_string());
        }
        return Ok(project
            .files
            .keys()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join("\n"));
    }
    let mut rows = vec![];
    let mut lines = vec![];
    for (name, binding) in &project.files[entry].bindings {
        if !binding.public && &binding.target.module != entry {
            continue;
        }
        let target = &binding.target;
        let Some(def) = project.definition(target) else {
            continue;
        };
        if def.is_type_declaration() {
            continue;
        }
        let effects = project
            .effects(target)
            .ok_or_else(|| format!("missing effect summary for {name}"))?
            .with_witnesses();
        if json {
            rows.push(serde_json::json!({"name":name,"origin":target,"effects":effects}));
        } else {
            lines.push(format!(
                "{name}\n  {}",
                effects.to_string().replace('\n', "\n  ")
            ));
        }
    }
    if json {
        serde_json::to_string_pretty(&rows).map_err(|e| e.to_string())
    } else {
        Ok(lines.join("\n"))
    }
}

const CODEC_USAGE: &str = "usage: tessera codec (encode|decode) PATH TYPE [INPUT|-]";

fn execute(
    mut args: Vec<String>,
    native_args: Vec<std::ffi::OsString>,
    file_flags: Vec<std::ffi::OsString>,
    json_failure: bool,
    trace_issue: &mut Option<&'static str>,
) -> Result<String, tessera::ExecutionFailure> {
    if args.first().is_some_and(|arg| arg == "run-restricted") {
        return restricted::run(&args[1..]);
    }
    let trace_out = trace_cli::take_destination(&mut args)?;
    let requested = take_edition(&mut args)?;
    if requested.is_some()
        && !args.first().is_some_and(|a| {
            matches!(
                a.as_str(),
                "run"
                    | "inspect"
                    | "build"
                    | "type"
                    | "plan"
                    | "certify"
                    | "suggest"
                    | "modules"
                    | "exports"
                    | "reference"
                    | "effects"
            )
        })
    {
        return Err("--edition requires a standalone source command".into());
    }
    if args.first().is_some_and(|s| s == "api-diff") {
        use tessera::modules::{Project, api_diff};
        let (old, new, consumer) = match &args[1..] {
            [old, new] => (old, new, None),
            [old, new, flag, path] if flag == "--consumer" => {
                (old, new, Some(Project::load_package(path)?))
            }
            _ => return Err("usage: tessera api-diff OLD NEW [--consumer PATH]".into()),
        };
        let review = api_diff::compare(
            &Project::interface(old)?,
            &Project::interface(new)?,
            consumer.as_ref(),
        )?;
        return Ok(serde_json::to_string_pretty(&review).map_err(|e| e.to_string())?);
    }
    if args.first().is_some_and(|s| s == "context") {
        return Ok(context_cli::run(&args[1..])?);
    }
    if args.first().is_some_and(|s| s == "machine") {
        return Ok(machine_cli::run(&args[1..])?);
    }
    if args.first().is_some_and(|s| s == "semantic-diff") {
        use tessera::modules::semantic_diff;
        let [_, old, new] = args.as_slice() else {
            return Err("usage: tessera semantic-diff OLD NEW".into());
        };
        let old = semantic_diff::load(std::path::Path::new(old))
            .map_err(|err| format!("before snapshot: {err}"))?;
        let new = semantic_diff::load(std::path::Path::new(new))
            .map_err(|err| format!("after snapshot: {err}"))?;
        let review = semantic_diff::compare(&old, &new)?;
        return Ok(serde_json::to_string_pretty(&review).map_err(|e| e.to_string())?);
    }
    if args.first().is_some_and(|s| s == "durable") {
        let [_, path, workflow, version] = args.as_slice() else {
            return Err("usage: tessera durable PATH WORKFLOW SCHEMA_VERSION".into());
        };
        let version = version
            .parse()
            .map_err(|_| "expected a positive 32-bit schema version")?;
        let linked = tessera::modules::Project::load(path)?.link()?;
        let plan = linked
            .scalar_plan()?
            .durable_plan(workflow, version)
            .map_err(|error| error.to_string())?;
        return Ok(serde_json::to_string_pretty(plan.schema()).map_err(|error| error.to_string())?);
    }
    if args.first().is_some_and(|s| s == "obligations") {
        const USAGE: &str = "usage: tessera obligations PATH [--only NAME]";
        let (path, only) = match &args[1..] {
            [flag] if flag == "--help" => return Ok(USAGE.into()),
            [path] if !path.starts_with('-') => (path, None),
            [path, flag, name]
                if !path.starts_with('-')
                    && flag == "--only"
                    && tessera::source::identifier(name) =>
            {
                (path, Some(name.as_str()))
            }
            _ => return Err(USAGE.into()),
        };
        let report = tessera::modules::inspect_refinements(std::path::Path::new(path), only)?;
        return Ok(serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?);
    }
    if args.first().is_some_and(|s| s == "codec") {
        use std::io::Read;
        use tessera::modules::codec::MAX_INPUT_BYTES;
        let [_, verb, path, name, tail @ ..] = args.as_slice() else {
            return Err(CODEC_USAGE.into());
        };
        let input = match tail {
            [] => "-",
            [file] => file,
            _ => return Err(CODEC_USAGE.into()),
        };
        if !matches!(verb.as_str(), "encode" | "decode") {
            return Err(CODEC_USAGE.into());
        }
        let project = tessera::modules::Project::interface(path)?;
        let item = project.interface_item(&project.workspace.entry, name, false, false)?;
        let schema = item.codec.ok_or("no public codec for this declaration")?;
        let mut raw = String::new();
        let limit = MAX_INPUT_BYTES as u64 + 1;
        if input == "-" {
            io::stdin().lock().take(limit).read_to_string(&mut raw)
        } else {
            fs::File::open(input).and_then(|file| file.take(limit).read_to_string(&mut raw))
        }
        .map_err(|_| "cannot read codec input as UTF-8")?;
        let value = if verb == "encode" {
            schema.encode_json(&raw)?
        } else {
            schema.decode_json(&raw)?
        };
        return Ok(value.to_string());
    }
    if args.first().is_some_and(|s| s == "case") {
        return Ok(case_cli::run(&args[1..])?);
    }
    if args.first().is_some_and(|s| s == "random") {
        return Ok(random_cli::run(&args[1..])?);
    }
    if args.first().is_some_and(|s| s == "trace") {
        return Ok(trace_cli::dispatch(&args[1..])?);
    }
    if args.first().is_some_and(|s| s == "events") {
        use std::io::Read;
        use tessera::observe::events::{MAX_BYTES, decode};
        let [_, verb, path] = args.as_slice() else {
            return Err("usage: tessera events check FILE".into());
        };
        if verb != "check" {
            return Err("usage: tessera events check FILE".into());
        }
        let mut bytes = vec![];
        std::fs::File::open(path)
            .and_then(|file| file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes))
            .map_err(|_| "cannot read event file")?;
        let report = decode(&bytes)?.validate()?;
        return Ok(serde_json::to_string_pretty(&report).map_err(|_| "cannot encode event report")?);
    }
    if args.first().is_some_and(|s| {
        matches!(
            s.as_str(),
            "fetch"
                | "update"
                | "run"
                | "inspect"
                | "plan"
                | "modules"
                | "exports"
                | "reference"
                | "effects"
                | "build"
        )
    }) {
        let locked = args.iter().any(|s| s == "--locked");
        let offline = args.iter().any(|s| s == "--offline");
        args.retain(|s| s != "--locked" && s != "--offline");
        if matches!(args[0].as_str(), "fetch" | "update") {
            let usage = "usage: tessera (fetch | update ALIAS) [PATH] [--offline] [--locked]";
            let update = if args[0] == "update" {
                if args.len() < 2 || locked || offline {
                    return Err(usage.into());
                }
                Some(args.remove(1))
            } else {
                None
            };
            if args.len() > 2 {
                return Err(usage.into());
            }
            let workspace = tessera::modules::Workspace::fetch(
                args.get(1).map_or(".", String::as_str),
                tessera::modules::Fetch {
                    locked,
                    offline,
                    update,
                },
            )?;
            return Ok(workspace
                .lock_changes
                .into_iter()
                .chain(
                    workspace
                        .packages
                        .iter()
                        .map(|(root, p)| format!("{} {}", p.name, root.display())),
                )
                .collect::<Vec<_>>()
                .join("\n"));
        }
    }
    if args
        .first()
        .is_some_and(|s| matches!(s.as_str(), "exports" | "reference" | "modules" | "effects"))
    {
        if args.len() < 2 {
            return Err(format!("{MODULE_REPORT_USAGE} | {REFERENCE_USAGE}").into());
        }
        return Ok(module_report(&args, requested)?);
    }
    if args.first().is_some_and(|s| s == "primitives") {
        let args = &args[1..];
        let (args, json) = match args {
            [rest @ .., flag] if flag == "--json" => (rest, true),
            _ => (args, false),
        };
        let name = match args {
            [] => None,
            [name] => Some(name.as_str()),
            _ => return Err("usage: tessera primitives [NAME] [--json]".into()),
        };
        if json {
            return Ok(tessera::catalogue::query(name)?.to_string());
        }
        return Ok(tessera::catalogue::entries(name)?
            .into_iter()
            .map(|p| p.describe())
            .collect::<Vec<_>>()
            .join("\n\n"));
    }
    if args.first().is_some_and(|s| s == "prelude") {
        use tessera::modules::{EDITION, PRELUDE};
        return match &args[1..] {
            [] => Ok(format!("Edition {EDITION} prelude\n{}", PRELUDE.join("\n"))),
            [flag] if flag == "--json" => serde_json::to_string_pretty(
                &serde_json::json!({"edition":EDITION,"names":PRELUDE}),
            )
            .map_err(|e| e.to_string().into()),
            _ => Err("usage: tessera prelude [--json]".into()),
        };
    }
    let only = if args.first().is_some_and(|s| {
        matches!(
            s.as_str(),
            "build" | "run" | "inspect" | "plan" | "type" | "suggest" | "certify"
        )
    }) {
        take_only(&mut args)?
    } else {
        None
    };
    let no_data_opt = args
        .iter()
        .filter(|arg| arg.as_str() == "--no-data-opt")
        .count();
    if no_data_opt != 0 {
        if no_data_opt != 1
            || !matches!(args.first().map(String::as_str), Some("run" | "plan"))
            || trace_out.is_some()
            || args.iter().any(|arg| {
                matches!(
                    arg.as_str(),
                    "--dims" | "--dictionary" | "--dictionary-source"
                )
            })
        {
            return Err(
                "--no-data-opt is accepted once on typed scalar run or plan --explain".into(),
            );
        }
        args.retain(|arg| arg != "--no-data-opt");
        if args[0] == "plan" && args.get(2).is_some_and(|arg| arg != "--explain") {
            return Err("--no-data-opt requires plan --explain".into());
        }
    }
    let mut grants = LaunchGrants::take(&mut args, native_args, file_flags)?;
    let strict_opt = args.extract_if(.., |arg| arg == "--strict-opt").count();
    if strict_opt != 0 {
        if strict_opt != 1
            || trace_out.is_some()
            || args.iter().any(|arg| arg == "--dims")
            || !matches!(
                (
                    args.first().map(String::as_str),
                    args.get(2).map(String::as_str)
                ),
                (Some("run" | "inspect"), _) | (Some("plan"), None | Some("--explain"))
            )
        {
            return Err("--strict-opt is accepted once on scalar run, inspect, or plan --explain, without trace capture or --dims".into());
        }
        grants.strict_opt = true;
    }
    if args.first().is_some_and(|s| s == "build") {
        return build_native(&args, only.as_deref(), requested, json_failure);
    }
    if let [cmd, path, rest @ .., flag, dims] = args.as_slice()
        && matches!(cmd.as_str(), "run" | "inspect")
        && flag == "--dims"
        && rest.len() <= 1
    {
        if grants.limits.enabled() {
            return Err(tessera::ExecutionFailure::unsupported_target(
                "run",
                "array",
                "execution contracts require a scalar entry without --dims",
            ));
        }
        grants.require_ordered_entry()?;
        let linked = program_source(path, only.as_deref(), requested, json_failure)?;
        if linked.ordered_plan()?.is_some() {
            return Err("--dims requires an array signature".into());
        }
        let program = linked
            .composite_program_with_failure()
            .map_err(|e| linked.execution_failure(e))?;
        if program.scalar_inputs() {
            if !program.takes_dims() {
                return Err("--dims requires an array signature".into());
            }
            program
                .check_scalar_disclosure(cmd == "inspect")
                .map_err(|failure| linked.execution_failure(failure))?;
            let raw = read_raw_input(rest.first().map_or("-", String::as_str))?;
            let run = program.run_scalar_dims(&raw, dims, cmd == "inspect");
            return printed(&linked, run);
        }
        if program.real_inputs() {
            return real_input(
                &program,
                rest.first().map_or("-", String::as_str),
                dims,
                cmd == "inspect",
            )
            .map_err(|failure| linked.execution_failure(failure));
        }
        let file = rest.first().map_or("-", String::as_str);
        return integer_input(&linked, &program, file, dims, cmd == "inspect");
    }
    if let [cmd, path] = args.as_slice()
        && cmd == "type"
    {
        let linked = program_source(path, only.as_deref(), requested, json_failure)?;
        if let Some(plan) = linked.ordered_plan()? {
            return Ok(plan.explain());
        }
        if linked.requires_linked_scalars() {
            return linked
                .composite_program_with_failure()
                .map(|p| p.explain())
                .map_err(|e| linked.execution_failure(e));
        }
        return linked
            .describe_types()
            .map_err(|e| linked.execution_failure(e));
    }
    let usage = "usage: tessera (run|inspect) PROGRAM.tes [INPUT|-] [--json]\n       tessera plan PROGRAM.tes [--lean | --certificate]\n       tessera certify PROGRAM.tes [--fresh]\n       tessera suggest PROGRAM.tes [--header]\n       tessera spec FILE.tes|- [--only NAME] [--repair | --json [(--field NAME | --select EXPR) [--input FILE|-]]]\n       tessera completions FILE.tes|- --only CALLER --select FIELD --input FILE|-\n       tessera learn DIR [--source NAME | --lean NAME] [--no-lean | --fresh]\n       tessera synth FILE.tes|- [--only NAME] [--write] [--learn DIR] [--use NAME=FILE]... [--enumerate | --no-joint] [--source] [--input FILE|-] [--no-lean | --fresh] [--certify | --certificate] [--branch-proofs]\n       tessera check PROGRAM.tes [--input FILE] [--against REFERENCE.tes] [--find-failure] [--no-lean | --fresh] [--explain-reuse]";
    let help = format!(
        "{usage}\n       tessera type PROGRAM.tes\n       tessera (run|inspect) ARRAY.tes [INPUT|-] --dims m=2,n=3\n       tessera build PROGRAM.tes [--target cpu|cuda|cuda-tree|cublas] -o OUTPUT [--profile production|simulation|replay|durable] [--workflow NAME --schema-version VERSION] [--dependency-inventory] [--require-first-failure] [--train INPUT] [--build-timings] [--json]\n       tessera build PROGRAM.tes -o OUTPUT --backend cranelift|llvm --runtime-dir DIR --runtime-requirement FILE [--dump-ssa FILE] [--build-timings] [--dependency-inventory] [--json]\n       tessera build PROGRAM.tes -o OUTPUT --grouped-training CONFIG --numerical-policy cpu-grouped-v1 [--dependency-inventory] [--json]\n       tessera plan MIXED.tes --rust|--ptx|--ptx-tree\n       tessera plan ARRAY.tes --rust-observed\n       tessera plan INDEXED.tes --safety < INPUT\n       tessera fmt [--check] (FILE... | -)\n       tessera rename FILE (NAME | LINE:COLUMN) NEW\n       tessera serve [--observe]\n       tessera lsp"
    );
    let help = format!(
        "{help}\n       tessera modules PATH [--json]\n       tessera exports PATH [--json] [--expanded]\n       {}\n       {REFERENCE_USAGE}\n       tessera prelude [--json]\n       tessera fetch [PATH] [--locked] [--offline]\n       tessera update ALIAS [PATH]",
        context_cli::USAGE
    );
    let help = format!(
        "{help}\n       tessera effects PATH [--json]\n       tessera primitives [NAME] [--json]\n       tessera obligations PATH [--only NAME]\n       {}\n       {}\n       {}\n       {}\n       {}\n       {}\n       tessera random --help",
        native_tests::USAGE,
        coverage_cli::USAGE,
        bench_cli::USAGE,
        simulation_cli::USAGE,
        machine_cli::USAGE,
        assurance_cli::USAGE
    );
    let help = format!(
        "{help}\n       select a local definition in a file with --only NAME (run, inspect, plan, type, build, suggest, certify, spec, synth)\n       tessera synth FILE.tes --only NAME --write"
    );
    let help = format!(
        "{help}\n       standalone sources: --edition 1 (packages select edition in tessera.toml)"
    );
    let help = format!(
        "{help}\n       tessera plan PROGRAM.tes (--dictionary | --dictionary-source)\n         --dictionary-source includes fingerprints; use only with public sources\n       tessera events check FILE"
    );
    let help = format!(
        "{help}\n       tessera api-diff OLD NEW [--consumer PATH]\n       tessera semantic-diff OLD NEW\n       {}\n       {CODEC_USAGE}\n       {}",
        review_cli::USAGE,
        migration_cli::USAGE
    );
    let help = format!(
        "{help}\n       tessera abi header\n       {}",
        restricted::USAGE
    );
    let help = format!(
        "{help}\n       tessera plan INTEGER.tes [--explain | --json | --costs]\n       tessera plan (SCALAR.tes|HOST_EFFECTS.tes) [--explain [--no-data-opt] | --primitives]\n       tessera run SCALAR.tes [INPUT|-] [--no-data-opt] [--json]\n       tessera (run|inspect) HOST_EFFECTS.tes [INPUT|-] [--fs-root=DIR [--read=NAME]... [--write=NAME]...] [--stdin] [--stdout] [--stderr] [--args] [--env=NAME]... [--random-system] [--crypto-entropy] [--clock-monotonic] [--clock-wall] [--timer] [--json] [-- ARG...]"
    );
    let help = [
        help.as_str(),
        "tessera (run|inspect) SCALAR.tes [INPUT|-] [--max-work=N] [--max-memory=N] [--require-termination] [--json]",
        "tessera (run|inspect) SCALAR.tes [INPUT|-] --strict-opt\n       tessera plan SCALAR.tes --explain --strict-opt",
        trace_cli::RUN_USAGE,
        trace_cli::CHECK_USAGE,
        trace_cli::QUERY_USAGE,
        trace_cli::COMPARE_USAGE,
        trace_cli::EXPORT_USAGE,
        trace_cli::LAST_USAGE,
        trace_cli::EXPLAIN_USAGE,
        replay_cli::USAGE,
        replay_cli::CHECK_USAGE,
        replay_cli::RECORD_USAGE,
        replay_cli::MINIMIZE_USAGE,
        replay_cli::PROPOSE_USAGE,
        replay_cli::APPLY_USAGE,
    ]
    .join("\n       ");
    let usage = help.as_str();
    if !(2..=3).contains(&args.len())
        || !matches!(
            args[0].as_str(),
            "run" | "inspect" | "plan" | "suggest" | "certify"
        )
    {
        return Err(usage.into());
    }
    let path = &args[1];
    if grants.stdin && path == "-" {
        return Err("--stdin requires a program path, not source on stdin".into());
    }
    if trace_out.is_some()
        && (path.starts_with('-')
            || args
                .get(2)
                .is_some_and(|input| input != "-" && input.starts_with('-')))
    {
        return Err(trace_cli::RUN_USAGE.into());
    }
    if args[0] == "plan"
        && let Some(flag @ ("--dictionary" | "--dictionary-source")) =
            args.get(2).map(String::as_str)
    {
        use tessera::observe::{Dictionary, Mode, Policy};
        let policy = if flag == "--dictionary-source" {
            Policy::LocalSource
        } else {
            Policy::Metadata
        };
        let dictionary = Dictionary::inspect_path(
            std::path::Path::new(path),
            only.as_deref(),
            requested,
            Mode::Optimized,
            policy,
        )?;
        return serde_json::to_string_pretty(&dictionary)
            .map_err(|_| "could not format dictionary".into());
    }
    let linked = program_source(path, only.as_deref(), requested, json_failure)?;
    execute_source(
        &args,
        usage,
        &linked,
        trace_out.as_ref(),
        trace_issue,
        grants,
        no_data_opt != 0,
    )
}

fn report_warnings(project: &tessera::modules::Project) {
    for (file, warning) in project.warnings() {
        eprintln!("{}", warning.diagnostic(file));
    }
}

fn standalone_warnings(file: &std::path::Path, text: &str) {
    for warning in tessera::modules::prelude_warnings(text) {
        eprintln!("{}", warning.diagnostic(file));
    }
}

fn program_source(
    path: &str,
    only: Option<&str>,
    requested: Option<&str>,
    json_failure: bool,
) -> Result<tessera::modules::Linked, tessera::ExecutionFailure> {
    let file = std::path::Path::new(path);
    if !file.is_dir() && !file.ends_with("tessera.toml") {
        let text = fs::read_to_string(file).map_err(|e| format!("{path}: {e}"))?;
        let text = tessera::modules::production_source(&text);
        if only.is_none()
            && !has_main(&text)
            && !tessera::modules::has_interface(&text)
            && !tessera::modules::Workspace::owns_file(file)?
        {
            if !json_failure {
                standalone_warnings(file, &text);
            }
            let source = tessera::source::strip(&text).map_err(|e| format!("{path}: {e}"))?;
            return Ok(tessera::modules::Linked::standalone(file, source));
        }
    }
    let project = tessera::modules::Project::load_edition(path, requested)?;
    if !json_failure {
        report_warnings(&project);
    }
    project.link_entry_with_failure(only, file.is_dir() || file.ends_with("tessera.toml"))
}

#[derive(Default)]
struct LaunchGrants {
    stdin: bool,
    fs_root: Option<std::path::PathBuf>,
    reads: std::collections::BTreeSet<std::ffi::OsString>,
    writes: std::collections::BTreeSet<std::ffi::OsString>,
    stdout: bool,
    stderr: bool,
    args: Option<Vec<std::ffi::OsString>>,
    env: std::collections::BTreeSet<String>,
    random_system: bool,
    crypto_entropy: bool,
    monotonic: bool,
    wall: bool,
    timer: bool,
    limits: tessera::ExecutionLimits,
    strict_opt: bool,
}

fn native_flag_value<'a>(
    argument: &'a std::ffi::OsStr,
    prefix: &str,
) -> Option<&'a std::ffi::OsStr> {
    debug_assert!(prefix.is_ascii());
    let value = argument
        .as_encoded_bytes()
        .strip_prefix(prefix.as_bytes())?;
    // SAFETY: `value` comes from this OsStr, split just after an ASCII prefix.
    Some(unsafe { std::ffi::OsStr::from_encoded_bytes_unchecked(value) })
}

impl LaunchGrants {
    fn take(
        args: &mut Vec<String>,
        native_args: Vec<std::ffi::OsString>,
        file_flags: Vec<std::ffi::OsString>,
    ) -> Result<Self, String> {
        let mut grants = Self::default();
        if matches!(args.first().map(String::as_str), Some("run" | "inspect")) {
            for flag in args.extract_if(1.., |arg| {
                arg.starts_with("--max-work=")
                    || arg.starts_with("--max-memory=")
                    || matches!(
                        arg.as_str(),
                        "--max-work" | "--max-memory" | "--require-termination"
                    )
            }) {
                if flag == "--require-termination" {
                    if std::mem::replace(&mut grants.limits.require_termination, true) {
                        return Err(format!("duplicate flag {flag}"));
                    }
                    continue;
                }
                let (key, value) = flag
                    .split_once('=')
                    .ok_or_else(|| format!("use {flag}=N (a nonnegative integer)"))?;
                let value = value
                    .parse::<usize>()
                    .map_err(|_| format!("{key} requires a nonnegative integer"))?;
                let limit = if key == "--max-work" {
                    &mut grants.limits.work
                } else {
                    &mut grants.limits.memory
                };
                if limit.replace(value).is_some() {
                    return Err(format!("duplicate flag {key}"));
                }
            }
            for flag in file_flags {
                if let Some(root) = native_flag_value(&flag, "--fs-root=") {
                    if root.is_empty() {
                        return Err("--fs-root=DIR requires a directory path".into());
                    }
                    if grants.fs_root.replace(root.into()).is_some() {
                        return Err("duplicate flag --fs-root".into());
                    }
                } else if let Some(name) = native_flag_value(&flag, "--read=") {
                    if name.is_empty() {
                        return Err("--read=NAME requires an exact file name".into());
                    }
                    if !grants.reads.insert(name.to_owned()) {
                        return Err(format!("duplicate read grant {name:?}"));
                    }
                } else if let Some(name) = native_flag_value(&flag, "--write=") {
                    if name.is_empty() {
                        return Err("--write=NAME requires an exact file name".into());
                    }
                    if !grants.writes.insert(name.to_owned()) {
                        return Err(format!("duplicate write grant {name:?}"));
                    }
                }
            }
            if grants.fs_root.is_none() {
                if !grants.reads.is_empty() {
                    return Err("--read=NAME requires --fs-root=DIR".into());
                }
                if !grants.writes.is_empty() {
                    return Err("--write=NAME requires --fs-root=DIR".into());
                }
            }
            let mut grant_args = false;
            while let Some(flag) = args.last() {
                if let Some(name) = flag.strip_prefix("--env=") {
                    if name.is_empty() || name.contains(['=', '\0']) {
                        return Err("--env=NAME requires a valid environment name".into());
                    }
                    if !grants.env.insert(name.into()) {
                        return Err(format!("duplicate flag {flag}"));
                    }
                    args.pop();
                    continue;
                }
                let enabled = match flag.as_str() {
                    "--stdin" => &mut grants.stdin,
                    "--stdout" => &mut grants.stdout,
                    "--stderr" => &mut grants.stderr,
                    "--args" => &mut grant_args,
                    "--random-system" => &mut grants.random_system,
                    "--crypto-entropy" => &mut grants.crypto_entropy,
                    "--clock-monotonic" => &mut grants.monotonic,
                    "--clock-wall" => &mut grants.wall,
                    "--timer" => &mut grants.timer,
                    _ => break,
                };
                if *enabled {
                    return Err(format!("duplicate flag {flag}"));
                }
                *enabled = true;
                args.pop();
            }
            if grant_args {
                grants.args = Some(native_args);
            } else if !native_args.is_empty() {
                return Err("application arguments after -- require --args".into());
            }
        }
        Ok(grants)
    }

    fn require_ordered_entry(&self) -> Result<(), tessera::ExecutionFailure> {
        for (requested, flag) in [
            (self.stdin, "--stdin"),
            (self.fs_root.is_some(), "--fs-root=DIR"),
            (self.stdout, "--stdout"),
            (self.stderr, "--stderr"),
            (self.args.is_some(), "--args"),
            (!self.env.is_empty(), "--env=NAME"),
            (self.random_system, "--random-system"),
            (self.crypto_entropy, "--crypto-entropy"),
            (self.monotonic, "--clock-monotonic"),
            (self.wall, "--clock-wall"),
            (self.timer, "--timer"),
        ] {
            if requested {
                return Err(format!("{flag} requires an ordered host-effect entry").into());
            }
        }
        Ok(())
    }

    fn system_clock(&self) -> bool {
        self.monotonic || self.wall || self.timer
    }
}

fn launch_ordered(
    plan: &tessera::modules::OrderedPlan<'_>,
    input: &str,
    inspect: bool,
    requested: LaunchGrants,
) -> Result<String, tessera::ExecutionFailure> {
    use tessera::modules::{
        Capability, DirectoryProvider, EffectBindings, EffectGrants, StreamProvider,
    };

    if requested.limits.enabled() {
        plan.check_execution_limits(requested.limits)?;
    }
    let mut provider = StreamProvider::new(requested.stdout.then(io::stdout));
    let mut grants = EffectGrants::default();
    if requested.stdin {
        if input == "-" {
            return Err("--stdin requires a separate launcher INPUT file".into());
        }
        provider = provider.with_os_stdin();
        grants = grants.stdin();
    }
    if requested.system_clock() {
        provider = provider.with_system_clock();
    }
    if let Some(root) = requested.fs_root {
        let mut directory = DirectoryProvider::open_root(&root)
            .map_err(|error| format!("--fs-root={root:?}: {error}"))?;
        if plan.uses(Capability::ReplaceFileAtomic) {
            directory = directory.with_reserved_staging();
        }
        provider = provider.with_directory(directory);
        for name in requested.reads {
            grants = grants.read_native(name);
        }
        for name in requested.writes {
            grants = grants.write_native(name);
        }
    }
    if requested.stdout {
        grants = grants.stdout();
    }
    if requested.stderr {
        provider = provider.with_stderr(io::stderr());
        grants = grants.stderr();
    }
    if let Some(args) = requested.args {
        provider = provider.with_args(args);
        grants = grants.args();
    }
    if !requested.env.is_empty() {
        provider = provider.with_os_environment();
        for name in requested.env {
            grants = grants.env(name);
        }
    }
    if requested.random_system {
        provider = provider.with_os_seeds();
        grants = grants.random_system();
    }
    if requested.crypto_entropy {
        provider = provider.with_os_entropy();
        grants = grants.crypto_entropy();
    }
    if requested.monotonic {
        grants = grants.monotonic_clock();
    }
    if requested.wall {
        grants = grants.wall_clock();
    }
    if requested.timer {
        grants = grants.timer();
    }
    if plan.holds_brackets() {
        provider = provider
            .with_signals()
            .map_err(|error| format!("signals: {error}"))?;
    }
    // The CLI launches a local task with its operator's ceiling. The plan
    // further restricts it using the linked package manifests.
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    plan.check_disclosure(inspect)?;
    plan.preflight(&bindings)?;
    let raw = if input == "-" && !plan.takes_input() {
        // Reading would wait for input that is never used. Native builds of
        // these programs do not read it either.
        Ok(String::new())
    } else if input == "-" {
        io::read_to_string(io::stdin().lock())
    } else {
        fs::read_to_string(input)
    }
    .map_err(|e| format!("input {input}: {e}"))?;
    let run = if requested.limits.enabled() || requested.strict_opt {
        plan.run_entry_limited(&raw, inspect, &mut bindings, requested.limits)
    } else {
        plan.run_entry(&raw, inspect, &mut bindings)
    };
    let (result, warnings) = run.inspect_err(tessera::modules::finish_stopped)?;
    for warning in warnings {
        use io::Write;
        let _ = writeln!(io::stderr().lock(), "{}", plan.warning(&warning));
    }
    Ok(result)
}

fn execute_source(
    args: &[String],
    usage: &str,
    linked: &tessera::modules::Linked,
    trace_out: Option<&trace_cli::Destination>,
    trace_issue: &mut Option<&'static str>,
    grants: LaunchGrants,
    no_data_opt: bool,
) -> Result<String, tessera::ExecutionFailure> {
    let source = &linked.source;
    let diagnostic = |e| linked.diagnostic(e);
    let path = &args[1];
    if grants.limits.enabled() || grants.strict_opt {
        if trace_out.is_some() {
            return Err("execution contracts are unavailable with trace capture".into());
        }
        let mut plan = match linked.ordered_plan()? {
            Some(plan) => plan,
            None => {
                grants.require_ordered_entry()?;
                linked.scalar_plan().map_err(|error| {
                    let target = if grants.strict_opt {
                        "strict scalar optimization policy"
                    } else {
                        "scalar execution contracts"
                    };
                    tessera::ExecutionFailure::unsupported_target(&args[0], target, error)
                })?
            }
        };
        if grants.strict_opt {
            plan.require_verified_optimizations();
            if args[0] == "plan" {
                return Ok(plan.explain());
            }
        }
        return launch_ordered(
            &plan,
            args.get(2).map_or("-", String::as_str),
            args[0] == "inspect",
            grants,
        );
    }
    if let Some(mut plan) = linked.ordered_plan()? {
        if no_data_opt {
            plan.disable_data_optimizations();
        }
        return match (args[0].as_str(), args.get(2).map(String::as_str)) {
            ("plan", None | Some("--explain")) => Ok(plan.explain()),
            ("plan", Some("--primitives")) => Ok(plan.primitive_plan().to_string()),
            (cmd @ ("run" | "inspect"), input) => {
                if trace_out.is_some() {
                    return Err(trace_cli::UNSUPPORTED.into());
                }
                launch_ordered(&plan, input.unwrap_or("-"), cmd == "inspect", grants)
            }
            _ => Err(tessera::ExecutionFailure::unsupported_target(
                &args[0],
                "provider",
                "ordered standard-library operations support only run, inspect, or plan --explain",
            )),
        };
    }
    grants.require_ordered_entry()?;
    if linked.requires_linked_scalars()
        || !tessera::report_header(source) && tessera::composite::Program::uses_extensions(source)
    {
        if trace_out.is_some() {
            return Err(trace_cli::UNSUPPORTED.into());
        }
        let arg = args.get(2).map(String::as_str);
        // Keep the standalone reduction proof and array-returning Rust export
        // for the original fragment. Execution always uses the mixed graph.
        if !no_data_opt
            && args[0] == "plan"
            && arg.is_some()
            && arg != Some("--rust-observed")
            && let Ok(program) = tessera::indexed::Program::parse(source)
        {
            return match (program.plan(), arg) {
                (Some(p), Some("--safety")) => Ok(p.safety(&read_input("-")?)),
                (Some(p), Some("--rust")) => Ok(p.rust()),
                (Some(p), Some("--lean")) => Ok(p.lean()?),
                _ => Err("no such indexed export for this program".into()),
            };
        }
        let mut mixed = linked
            .composite_program_with_failure()
            .map_err(|e| linked.execution_failure(e))?;
        if no_data_opt {
            mixed.disable_data_optimizations()?;
        }
        return match (args[0].as_str(), arg) {
            ("plan", None) => Ok(mixed.explain_linked(Some(linked))),
            ("plan", Some("--explain")) if mixed.scalar_inputs() => Ok(mixed.explain()),
            ("plan", Some("--primitives")) => Ok(mixed.primitive_plan().to_string()),
            ("plan", Some("--rust")) => Ok(mixed.rust()?),
            ("plan", Some("--rust-observed")) => {
                Ok(mixed
                    .linked_rust_array_observed(tessera::composite::NativePlan::Auto, linked)?)
            }
            ("plan", Some("--ptx")) => Ok(mixed.ptx(false)?),
            ("plan", Some("--ptx-tree")) => Ok(mixed.ptx(true)?),
            ("plan", Some("--lean")) => Ok(tessera::composite::Program::algebra(&[mixed])?),
            (cmd @ ("run" | "inspect"), _) if mixed.scalar_inputs() => {
                mixed
                    .check_scalar_disclosure(cmd == "inspect")
                    .map_err(|failure| linked.execution_failure(failure))?;
                let file = arg.unwrap_or("-");
                let raw = if file == "-"
                    && !mixed.takes_input()
                    && io::IsTerminal::is_terminal(&io::stdin())
                {
                    // Do not wait for input that the program does not take.
                    // Piped input is still read, and rejected.
                    Ok(String::new())
                } else if file == "-" {
                    io::read_to_string(io::stdin())
                } else {
                    fs::read_to_string(file)
                }
                .map_err(|e| format!("input {file}: {e}"))?;
                let run = if cmd == "run" {
                    mixed.run_scalar_entry(&raw)
                } else {
                    mixed.run_scalars(&raw, cmd == "inspect")
                };
                printed(linked, run)
            }
            (cmd @ ("run" | "inspect"), _) if mixed.real_inputs() => {
                real_input(&mixed, arg.unwrap_or("-"), "", cmd == "inspect")
                    .map_err(|failure| linked.execution_failure(failure))
            }
            (cmd @ ("run" | "inspect"), _) => {
                integer_input(linked, &mixed, arg.unwrap_or("-"), "", cmd == "inspect")
            }
            _ => Err("unsupported command for composite graph".into()),
        };
    }
    if no_data_opt {
        return Err("--no-data-opt requires a typed scalar entry".into());
    }
    let timing = (args[0] == "plan" && args.get(2).is_some_and(|flag| flag == "--costs"))
        .then(std::time::Instant::now);
    let graph = tessera::parse(source).map_err(&diagnostic)?;
    if let Some(start) = timing {
        return Ok(
            serde_json::to_string_pretty(&graph.explain_costs(start.elapsed()))
                .map_err(|e| e.to_string())?,
        );
    }
    let ui = Terminal::stdout();
    if args[0] == "certify" {
        let fresh = match args.get(2).map(String::as_str) {
            None => false,
            Some("--fresh") => true,
            _ => return Err(usage.into()),
        };
        let deps = worker::LeanBackend::persistent(fresh)
            .certify_graph(&graph)
            .map_err(|e| format!("Graph equivalence unconfirmed: {e}"))?;
        ui.file(path);
        ui.success(&format!(
            "Lean 4.36.0 checked graph equivalence: {} prefix rewrites.",
            graph.obligations().len()
        ));
        ui.note("Ordered fields and strict failure agree in the exported graph model.");
        ui.note(&format!(
            "Axioms: {}",
            if deps.is_empty() {
                "none".into()
            } else {
                deps.join(", ")
            }
        ));
        return Ok(String::new());
    }
    if args[0] == "suggest" {
        let s = graph.suggest().map_err(|e| format!("{path}: {e}"))?;
        return match args.get(2).map(String::as_str) {
            None => Ok(ui.suggestions(path, &s)),
            Some("--header") => Ok(s.promises.join("\n")),
            _ => Err(usage.into()),
        };
    }
    if args[0] == "plan" {
        return match args.get(2).map(String::as_str) {
            None => Ok(ui.plan(&graph)),
            Some("--explain") => Ok(graph.explain_plan().to_string()),
            Some("--json") => {
                Ok(serde_json::to_string_pretty(&graph.explain_plan())
                    .map_err(|e| e.to_string())?)
            }
            Some("--primitives") => Ok(graph.primitive_plan().to_string()),
            Some("--lean") => Ok(graph.plan(true)),
            Some("--certificate") => Ok(format!(
                "import StableTop\n{}#print axioms tesseraProof0",
                graph.certificate()
            )),
            _ => Err(usage.into()),
        };
    }
    let file = args.get(2).map(String::as_str).unwrap_or("-");
    let refuse = |why| linked.execution_failure(graph.input_refusal(why));
    let input = read_vector(file, refuse)?;
    let result = match trace_out {
        Some(destination) => trace_cli::run(&graph, input, destination, trace_issue),
        None => graph.run_with_failure(input, args[0] == "inspect", ToString::to_string),
    };
    result
        .map(|result| ui.output(&result, "Result"))
        .map_err(|failure| linked.execution_failure(failure))
}

fn real_input(
    p: &tessera::composite::Program,
    file: &str,
    dims: &str,
    inspect: bool,
) -> Result<String, tessera::ExecutionFailure> {
    use tessera::{ExecutionFailure, FailureClass};
    let (raw, dims) = read_cells(file, &p.input_axes(), dims, |why| p.input_refusal(why))?;
    let dims = dims.as_str();
    if p.f32_inputs() {
        let xs = raw
            .split_whitespace()
            .map(|s| {
                s.parse::<f32>().map_err(|_| {
                    ExecutionFailure::new(
                        FailureClass::Precondition,
                        "input",
                        format!("expected F32, got '{s}'"),
                    )
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        return p.run_f32_with_failure(&xs, dims, inspect);
    }
    let xs = raw
        .split_whitespace()
        .map(|s| {
            s.parse::<f64>().map_err(|_| {
                ExecutionFailure::new(
                    FailureClass::Precondition,
                    "input",
                    format!("expected F64, got '{s}'"),
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    p.run_real_with_failure(&xs, dims, inspect)
}
fn read_input(file: &str) -> Result<Vec<i64>, String> {
    let refuse =
        |why| tessera::ExecutionFailure::new(tessera::FailureClass::Precondition, "input", why);
    read_vector(file, refuse).map_err(|error| error.to_string())
}

fn read_raw_input(file: &str) -> Result<String, tessera::ExecutionFailure> {
    match file {
        "-" => io::read_to_string(io::stdin()),
        path => fs::read_to_string(path),
    }
    .map_err(|e| {
        tessera::ExecutionFailure::new(
            tessera::FailureClass::HostOperation,
            "input",
            format!("input {file}: {e}"),
        )
    })
}

/// The cells of the arguments, separated by spaces, and the lengths that a list
/// shows beside those that `dims` gives.
fn read_cells(
    file: &str,
    axes: &[Vec<String>],
    dims: &str,
    refuse: impl Fn(String) -> tessera::ExecutionFailure,
) -> Result<(String, String), tessera::ExecutionFailure> {
    let raw = read_raw_input(file)?;
    let axes: Vec<Vec<_>> = axes
        .iter()
        .map(|axes| axes.iter().map(String::as_str).collect())
        .collect();
    let axes: Vec<_> = axes.iter().map(Vec::as_slice).collect();
    match tessera::vector_input::list_cells(&raw, &axes, dims) {
        Some(list) => list.map_err(refuse),
        None => Ok((raw, dims.into())),
    }
}

/// Run on integers. The message about a word names a line of the input, so it
/// must not be read as a line of the source.
fn integer_input(
    linked: &tessera::modules::Linked,
    p: &tessera::composite::Program,
    file: &str,
    dims: &str,
    inspect: bool,
) -> Result<String, tessera::ExecutionFailure> {
    let axes = p.input_axes();
    let refuse = |why| linked.execution_failure(p.input_refusal(why));
    let (raw, dims) = read_cells(file, &axes, dims, refuse)?;
    let xs = integers(&raw, file)?;
    if p.array_inputs() {
        return p
            .run_dims_with_failure(&xs, &dims, inspect)
            .map_err(|failure| linked.execution_failure(failure));
    }
    let axis = axes[0][0].as_str();
    tessera::vector_input::check_dims(xs.len(), &[&[axis]], &dims).map_err(refuse)?;
    p.run_with_failure(&xs, inspect)
        .map_err(|failure| linked.execution_failure(failure))
}

/// The output of a scalar entry, after its warnings.
fn printed(
    linked: &tessera::modules::Linked,
    run: Result<(String, Vec<String>), tessera::ExecutionFailure>,
) -> Result<String, tessera::ExecutionFailure> {
    let (output, warnings) = run.map_err(|e| linked.execution_failure(e))?;
    for warning in warnings {
        eprintln!(
            "{}",
            linked.diagnostic(warning.replacen(":", ": warning:", 1))
        );
    }
    Ok(output)
}

/// The integers of one vector.
fn read_vector(
    file: &str,
    refuse: impl Fn(String) -> tessera::ExecutionFailure,
) -> Result<Vec<i64>, tessera::ExecutionFailure> {
    let (raw, _) = read_cells(file, &[vec!["n".into()]], "", refuse)?;
    integers(&raw, file)
}

fn integers(raw: &str, file: &str) -> Result<Vec<i64>, tessera::ExecutionFailure> {
    use tessera::{ExecutionFailure, FailureClass};
    let mut input = Vec::new();
    for (i, line) in raw.lines().enumerate() {
        for word in line.split_whitespace() {
            input.push(word.parse().map_err(|_| {
                ExecutionFailure::new(
                    FailureClass::Precondition,
                    "input",
                    format!("input {file} line {}: expected i64, got '{word}'", i + 1),
                )
            })?);
        }
    }
    Ok(input)
}

// Rewrite files in canonical layout, or with --check list the ones that differ.
fn fmt(args: &[String]) -> Result<ExitCode, String> {
    let mut args = args.to_vec();
    let requested = take_edition(&mut args)?;
    const USAGE: &str = "usage: tessera fmt [--check] (FILE... | -)";
    let check = args.iter().any(|a| a == "--check");
    let files: Vec<&String> = args.iter().filter(|a| *a != "--check").collect();
    if files.is_empty() || (files.len() > 1 && files.iter().any(|f| *f == "-")) {
        return Err(USAGE.into());
    }
    if let [f] = files.as_slice()
        && *f == "-"
    {
        let text = io::read_to_string(io::stdin()).map_err(|e| format!("-: {e}"))?;
        let formatted = tessera::format::format_file(&text).map_err(|e| format!("-: {e}"))?;
        if check {
            return Ok(if formatted == text {
                ExitCode::SUCCESS
            } else {
                println!("-");
                ExitCode::FAILURE
            });
        }
        print!("{formatted}");
        return Ok(ExitCode::SUCCESS);
    }
    for path in &files {
        tessera::modules::source_edition(std::path::Path::new(path), requested)?;
    }
    let mut differs = false;
    for path in files {
        let text = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        let formatted = tessera::format::format_file(&text).map_err(|e| format!("{path}: {e}"))?;
        if formatted == text {
            continue;
        }
        differs = true;
        if check {
            println!("{path}");
        } else {
            fs::write(path, formatted).map_err(|e| format!("{path}: {e}"))?;
        }
    }
    Ok(if check && differs {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

// Rename a definition, parameter, binding or index variable in place.
// NAME must be declared once; otherwise give LINE:COLUMN (one-based,
// columns in characters).
fn rename(args: &[String]) -> Result<ExitCode, String> {
    let mut args = args.to_vec();
    let requested = take_edition(&mut args)?;
    let [path, target, new] = args.as_slice() else {
        return Err("usage: tessera rename FILE (NAME | LINE:COLUMN) NEW".into());
    };
    tessera::modules::source_edition(path.as_ref(), requested)?;
    let text = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let (line, col) = if let Some((l, c)) = target.split_once(':')
        && let (Ok(l), Ok(c)) = (l.parse::<usize>(), c.parse::<usize>())
    {
        let l = l.checked_sub(1).ok_or("lines count from 1")?;
        let c = c.checked_sub(1).ok_or("columns count from 1")?;
        let row = text
            .lines()
            .nth(l)
            .ok_or(format!("{path}: no line {}", l + 1))?;
        let col = row.char_indices().nth(c).map_or(row.len(), |(b, _)| b);
        (l, col)
    } else {
        let found: Vec<_> = tessera::names::symbols(&text)
            .into_iter()
            .filter(|s| s.name == *target)
            .collect();
        match found.as_slice() {
            [s] => (s.declaration.line, s.declaration.start),
            [] => return Err(format!("{path}: no declaration of {target}")),
            many => {
                let lines: Vec<String> = many
                    .iter()
                    .map(|s| (s.declaration.line + 1).to_string())
                    .collect();
                return Err(format!(
                    "{path}: {target} is declared on lines {}; give LINE:COLUMN",
                    lines.join(", ")
                ));
            }
        }
    };
    let (symbol, out) =
        tessera::names::rename(&text, line, col, new).map_err(|e| format!("{path}: {e}"))?;
    fs::write(path, out).map_err(|e| format!("{path}: {e}"))?;
    println!(
        "{path}: renamed {} to {new} in {} places",
        symbol.name,
        symbol.occurrences().len()
    );
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    let mut raw = env::args_os().skip(1).peekable();
    let application_args = raw
        .peek()
        .is_some_and(|cmd| cmd == "run" || cmd == "inspect");
    let mut args = Vec::new();
    let mut file_flags = Vec::new();
    for argument in raw.by_ref() {
        if application_args && argument == "--" {
            break;
        }
        if application_args
            && (native_flag_value(&argument, "--fs-root=").is_some()
                || native_flag_value(&argument, "--read=").is_some()
                || native_flag_value(&argument, "--write=").is_some())
        {
            file_flags.push(argument);
            continue;
        }
        let Ok(argument) = argument.into_string() else {
            terminal::error("Tessera command arguments must be Unicode text");
            return ExitCode::FAILURE;
        };
        args.push(argument);
    }
    let native_args = raw.collect();
    let mut trace_issue = None;
    let json_failure = matches!(
        args.first().map(String::as_str),
        Some("run" | "run-restricted" | "inspect" | "build")
    ) && args.iter().position(|a| a == "--json").is_some_and(|i| {
        args.remove(i);
        true
    });
    let result = match args.first().map(String::as_str) {
        Some(mode @ ("serve" | "lsp")) if args.len() == 1 => {
            service::serve(mode == "lsp", false).map_err(|e| e.to_string())
        }
        Some("serve") if args.get(1).is_some_and(|arg| arg == "--observe") && args.len() == 2 => {
            service::serve(false, true).map_err(|e| e.to_string())
        }
        Some("explain") => trace_cli::explain(&args[1..]),
        Some("__restricted-worker") => return restricted::worker(&args[1..]),
        #[cfg(unix)]
        Some("__lean-worker") => worker::managed::serve()
            .map(|()| ExitCode::SUCCESS)
            .map_err(|e| e.to_string()),
        Some("learn") => learn(&args[1..]),
        Some("synth") => synth(&args[1..]),
        Some("spec") => spec(&args[1..]),
        Some("assurance") => assurance_cli::run(&args[1..]),
        Some("completions") => completions(&args[1..]),
        Some("fmt") => fmt(&args[1..]),
        Some("rename") => rename(&args[1..]),
        Some("check") => check(&args[1..]).map(|()| ExitCode::SUCCESS),
        Some("test") => native_tests::run(&args[1..]),
        Some("bench") => bench_cli::run(&args[1..]),
        Some("case") if args.get(1).is_some_and(|arg| arg == "repair") => {
            case_cli::repair(&args[2..])
        }
        Some("sim") => simulation_cli::run(&args[1..]),
        Some("review") => review_cli::run(&args[1..]),
        Some("coverage") => coverage_cli::run(&args[1..], true),
        Some("replay") => replay_cli::run(&args[1..]),
        Some("migrate") => migration_cli::run(&args[1..]).map(|()| ExitCode::SUCCESS),
        Some("abi") => match &args[1..] {
            [command] if command == "header" => tessera::abi::header()
                .map_err(str::to_owned)
                .and_then(|header| {
                    use io::Write;
                    io::stdout()
                        .lock()
                        .write_all(header.as_bytes())
                        .map(|()| ExitCode::SUCCESS)
                        .map_err(|e| e.to_string())
                }),
            _ => Err("usage: tessera abi header".into()),
        },
        _ => match execute(
            args,
            native_args,
            file_flags,
            json_failure,
            &mut trace_issue,
        ) {
            Ok(text) => {
                if !text.is_empty() {
                    use io::Write;
                    if let Err(error) = writeln!(io::stdout().lock(), "{text}") {
                        terminal::error(&format!("output: {error}"));
                        return ExitCode::FAILURE;
                    }
                }
                Ok(ExitCode::SUCCESS)
            }
            Err(err) if json_failure => {
                use io::Write;
                let _ = writeln!(io::stderr().lock(), "{}", serde_json::json!(err));
                Ok(ExitCode::FAILURE)
            }
            Err(err) => Err(err.to_string()),
        },
    };
    let code = match result {
        Ok(code) => code,
        Err(err) => {
            terminal::error(&err);
            ExitCode::FAILURE
        }
    };
    // Failed --json commands reserve stderr for the original error document.
    if let Some(issue) = trace_issue
        && (!json_failure || code == ExitCode::SUCCESS)
    {
        use io::Write;
        let _ = writeln!(io::stderr().lock(), "trace: {issue}");
    }
    code
}

use std::{fs, process::Command};
use tessera::{
    ExecutionFailure, FailureClass,
    modules::{
        Capability, EffectBindings, EffectGrants, EffectProvider, OrderedPlan, Project,
        ProviderError, StreamProvider, Target,
    },
    observe::{
        CapturePolicy, Classification, Grant::Metadata, Mode, coverage::OrderedScalarCoverage,
    },
};

#[derive(Debug, PartialEq, Eq)]
enum Event {
    Read(String),
    Print(String),
    Write(String, String),
}

#[derive(Default)]
struct World {
    reads: usize,
    events: Vec<Event>,
}

impl EffectProvider for World {
    fn supports(&self, _: Capability) -> bool {
        true
    }

    fn read_text(&mut self, path: &str) -> Result<String, ProviderError> {
        self.events.push(Event::Read(path.into()));
        self.reads += 1;
        if matches!(path, "denied" | "abort") {
            return Err(ExecutionFailure::new(
                FailureClass::HostAbort,
                "readText",
                "fixture provider denied read",
            )
            .into());
        }
        Ok(format!("version {}", self.reads))
    }

    fn write_text(&mut self, path: &str, text: &str) -> Result<(), ProviderError> {
        self.events.push(Event::Write(path.into(), text.into()));
        Ok(())
    }

    fn print(&mut self, text: &str) -> Result<(), ProviderError> {
        self.events.push(Event::Print(text.into()));
        Ok(())
    }
}

fn fixture(source: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("app.tes");
    fs::write(&entry, source).unwrap();
    fs::write(
        dir.path().join("worker.tes"),
        include_str!("fixtures/ordered-effects/worker.tes"),
    )
    .unwrap();
    fs::write(
        dir.path().join("callbacks.tes"),
        include_str!("fixtures/ordered-effects/callbacks.tes"),
    )
    .unwrap();
    (dir, entry)
}

const APP: &str = include_str!("fixtures/ordered-effects/app.tes");
const MAP: &str = include_str!("fixtures/ordered-effects/map.tes");

#[test]
fn higher_order_helpers_instantiate_ordered_map_and_fold_without_grant_escalation() {
    let entry = "tests/fixtures/effect-parameters/app.tes";
    let project = Project::load(entry).unwrap();
    let linked = project.link_entry(Some("pure"), false).unwrap();
    let plan = linked.scalar_plan().unwrap();
    let empty = EffectGrants::default();
    let mut no_provider = StreamProvider::<Vec<u8>>::new(None);
    let mut bindings = EffectBindings::new(&mut no_provider, &empty, &empty, &empty);
    for run in [OrderedPlan::run, OrderedPlan::reference] {
        assert_eq!(
            run(&plan, "[[2,3]]", false, &mut bindings).unwrap().0,
            "⟨result: 7⟩"
        );
    }

    let allowed = EffectGrants::default().read("b").read("a").read("abort");
    let limited = EffectGrants::default().read("b").read("abort");
    for (name, granted, denied) in [
        (
            "main",
            "⟨result: [Ok(\"version 1\"), Ok(\"version 2\")]⟩",
            "⟨result: [Ok(\"version 1\"), Err(Denied)]⟩",
        ),
        ("countReads", "⟨result: 2⟩", "⟨result: 1⟩"),
    ] {
        let linked = project.link_entry(Some(name), false).unwrap();
        let plan = linked.ordered_plan().unwrap().unwrap();
        for run in [OrderedPlan::run, OrderedPlan::reference] {
            for (operator, package, delegated, expected, reads) in [
                (&allowed, &allowed, &allowed, granted, &["b", "a"][..]),
                (&limited, &allowed, &allowed, denied, &["b"][..]),
                (&allowed, &limited, &allowed, denied, &["b"][..]),
                (&allowed, &allowed, &limited, denied, &["b"][..]),
            ] {
                let mut world = World::default();
                let mut bindings = EffectBindings::new(&mut world, operator, package, delegated);
                assert_eq!(
                    run(&plan, r#"[["b","a"]]"#, false, &mut bindings)
                        .unwrap()
                        .0,
                    expected
                );
                assert_eq!(
                    world.events,
                    reads
                        .iter()
                        .map(|path| Event::Read((*path).into()))
                        .collect::<Vec<_>>()
                );
            }

            let mut world = World::default();
            let mut bindings = EffectBindings::new(&mut world, &allowed, &allowed, &allowed);
            let failure = run(&plan, r#"[["b","abort","a"]]"#, false, &mut bindings).unwrap_err();
            assert_eq!(failure.class, FailureClass::HostAbort);
            assert_eq!(
                world.events,
                [Event::Read("b".into()), Event::Read("abort".into())]
            );
        }
    }

    for (fixture, operation) in [("bound", "map at"), ("fold-bound", "fold at")] {
        let path = format!("tests/fixtures/effect-parameters/{fixture}.tes");
        let error = Project::load(&path).unwrap_err();
        for part in [
            "effects bound",
            "fs.read",
            "withInput at",
            operation,
            "tryReadText at",
        ] {
            assert!(error.contains(part), "missing {part}: {error}");
        }
    }
}

#[test]
fn exports_distinguish_immediate_and_latent_effect_parameters() {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args([
            "exports",
            "tests/fixtures/effect-parameters/helpers.tes",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let exports: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).unwrap();
    let effects = |name: &str| &exports.iter().find(|row| row["name"] == name).unwrap()["effects"];
    assert_eq!(
        effects("batch")["effect_parameters"]["invoke"],
        serde_json::json!({"callback": [1]})
    );
    assert_eq!(
        effects("reduce")["effect_parameters"]["invoke"],
        serde_json::json!({"step": [2]})
    );
    assert_eq!(
        effects("drain")["effect_parameters"]["pull"],
        serde_json::json!(["stream"])
    );
    assert!(effects("defer")["effect_parameters"].is_null());
    assert_eq!(
        effects("defer")["latent_stream_parameters"]["invoke"],
        serde_json::json!({"callback": [1]})
    );
}

#[test]
fn specialized_map_keeps_capture_and_invocation_effects_in_order() {
    use Event::{Print, Read};
    let (_dir, entry) = fixture(MAP);
    let project = Project::load(&entry).unwrap();
    let effect = |module, name: &str| {
        project
            .effects(&Target {
                module,
                definition: Some(name.into()),
            })
            .unwrap()
    };
    let worker = entry.with_file_name("callbacks.tes");
    assert!(effect(worker.clone(), "loader").inferred.is_empty());
    assert_eq!(effect(worker, "loadIf").inferred, ["fs.read"].into());
    assert_eq!(
        effect(entry, "main").inferred,
        ["fs.read", "io.stdout"].into()
    );

    let linked = project.link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let explanation = plan.explain();
    assert!(explanation.contains("(ordered)"), "{explanation}");
    assert!(explanation.contains("selects region"), "{explanation}");
    assert_eq!(explanation.matches("[fs.read]").count(), 1, "{explanation}");

    let grants = EffectGrants::default().read("path").read("abort").stdout();
    let capture = || Print("capture".into());
    let inputs = || Print("inputs".into());
    let after = || Print("after".into());
    for (input, output, events) in [
        (
            r#"[false, ["denied"]]"#,
            r#"⟨result: [Ok("")]⟩"#,
            vec![capture(), inputs(), after()],
        ),
        (
            r#"[true, ["denied"]]"#,
            "⟨result: [Err(Denied)]⟩",
            vec![capture(), inputs(), after()],
        ),
        (
            r#"[true, []]"#,
            "⟨result: []⟩",
            vec![capture(), inputs(), after()],
        ),
        (
            r#"[true, ["path", "path"]]"#,
            r#"⟨result: [Ok("version 1"), Ok("version 2")]⟩"#,
            vec![
                capture(),
                inputs(),
                Read("path".into()),
                Read("path".into()),
                after(),
            ],
        ),
    ] {
        for run in [OrderedPlan::run, OrderedPlan::reference] {
            let mut world = World::default();
            let mut bindings = EffectBindings::new(&mut world, &grants, &grants, &grants);
            assert_eq!(run(&plan, input, false, &mut bindings).unwrap().0, output);
            assert_eq!(world.events, events);
        }
    }
    let mut no_files = StreamProvider::new(Some(Vec::<u8>::new()));
    let bindings = EffectBindings::new(&mut no_files, &grants, &grants, &grants);
    let failure = plan.preflight(&bindings).unwrap_err();
    assert_eq!(failure.class, FailureClass::MissingProvider);
    assert_eq!(failure.operation.as_deref(), Some("fs.read"));

    for run in [OrderedPlan::run, OrderedPlan::reference] {
        let mut world = World::default();
        let mut bindings = EffectBindings::new(&mut world, &grants, &grants, &grants);
        let failure = run(
            &plan,
            r#"[true, ["path", "abort", "path"]]"#,
            false,
            &mut bindings,
        )
        .unwrap_err();
        assert_eq!(failure.class, FailureClass::HostAbort);
        assert_eq!(
            world.events,
            [
                capture(),
                inputs(),
                Read("path".into()),
                Read("abort".into())
            ]
        );
    }
}

#[test]
fn pure_bound_rejects_invoking_a_partial_or_returned_callback() {
    for argument in ["loadIf(false)", "loader(false)", "partial(false)"] {
        let source = format!(
            "use callbacks (loadIf, loader, partial)
main(paths)
  : Seq String → Seq (Result String IOError)
  effects
  ← paths → map({argument})\n"
        );
        let (_dir, entry) = fixture(&source);
        let error = Project::load(entry).unwrap_err();
        for part in ["effects bound", "fs.read", "callbacks.tes", "tryReadText"] {
            assert!(error.contains(part), "missing {part}: {error}");
        }
    }
    let (_dir, entry) = fixture(
        "main(paths)
  : Seq String → Seq String
  effects
  ← map(path ↦ path, paths)
",
    );
    let linked = Project::load(entry).unwrap().link().unwrap();
    let plan = linked.scalar_plan().unwrap();
    let mut provider = StreamProvider::<Vec<u8>>::new(None);
    let grants = EffectGrants::default();
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    assert_eq!(
        plan.run(r#"[["path"]]"#, false, &mut bindings).unwrap().0,
        r#"⟨result: ["path"]⟩"#
    );
}

#[test]
fn map_stops_before_later_effects_on_checked_failure() {
    for input_type in ["Seq Int", "Vec Int 3"] {
        let (_dir, entry) = fixture(&format!(
            "use std.io (printOrFail as print)
step(n) ←
  _ ← print(\"step\")
  quotient(8, n)
main(ns) : {input_type} → Seq Int ←
  result ← ns → map(step)
  _ ← print(\"after\")
  result
"
        ));
        let linked = Project::load(entry).unwrap().link().unwrap();
        let plan = linked.ordered_plan().unwrap().unwrap();
        let grants = EffectGrants::default().stdout();
        for run in [OrderedPlan::run, OrderedPlan::reference] {
            let mut world = World::default();
            let mut bindings = EffectBindings::new(&mut world, &grants, &grants, &grants);
            let failure = run(&plan, "[[2,0,4]]", false, &mut bindings).unwrap_err();
            assert_eq!(failure.class, FailureClass::Arithmetic);
            assert_eq!(failure.operation.as_deref(), Some("quotient"));
            assert_eq!(world.events, [0; 2].map(|_| Event::Print("step".into())));
        }
    }
}

#[test]
fn rank_map_callbacks_participate_in_effect_bounds() {
    for (input, map) in [("Vec Int 2", "map"), ("Matrix Int 2 2", "mapRows")] {
        let (_dir, entry) = fixture(&format!(
            "use std.io (print)
callback(row) ←
  _ ← print(\"step\")
  row
pub main(xs) : {input} → {input}
  effects
  ← xs → {map}(callback)
",
        ));
        let failure = Project::load(entry).unwrap_err();
        assert!(
            failure.contains("effects bound") && failure.contains("stdout"),
            "{failure}"
        );
    }
}

#[test]
fn parallel_map_rejects_effectful_invocations_after_specialization() {
    for mapper in ["loadIf(false)", "loader(false)", "partial(false)"] {
        let (_dir, entry) = fixture(&format!(
            "use callbacks (loadIf, loader, partial)
main(paths) : Seq String → Seq (Result String IOError) ←
  paths → parMap({mapper})"
        ));
        let linked = Project::load(entry).unwrap().link().unwrap();
        let message = linked.ordered_plan().err().expect("effectful parMap");
        assert!(
            message.contains("parMap callback must be pure"),
            "{message}"
        );
        assert!(message.contains("fs.read"), "{message}");
    }
}

#[test]
fn parallel_map_keeps_capture_effects_and_the_first_callback_failure() {
    let (_dir, entry) = fixture(
        r#"use std.io (print)
capture(base) ←
  _ ← print("capture")
  base
step(base, n) ← if n < 0 then quotient(base, 0) else toInt(toI64(n) + toI64(base))
main(ns) : Seq Int → Seq Int ←
  result ← parMap(step(capture(8)), ns)
  _ ← print("after")
  result
"#,
    );
    let linked = Project::load(entry).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().stdout();
    assert!(plan.explain().contains("CPU workers, ordered outcomes"));
    for run in [OrderedPlan::run, OrderedPlan::reference] {
        let mut world = World::default();
        let mut bindings = EffectBindings::new(&mut world, &grants, &grants, &grants);
        assert_eq!(
            run(&plan, "[[6,1,5,0]]", false, &mut bindings).unwrap().0,
            "⟨result: [14, 9, 13, 8]⟩"
        );
        assert_eq!(
            world.events,
            [Event::Print("capture".into()), Event::Print("after".into())]
        );

        let mut world = World::default();
        let mut bindings = EffectBindings::new(&mut world, &grants, &grants, &grants);
        let failure = run(
            &plan,
            "[[2,9223372036854775807,-1,4]]",
            false,
            &mut bindings,
        )
        .unwrap_err();
        assert_eq!(failure.class, FailureClass::Arithmetic);
        assert_eq!(failure.operation.as_deref(), Some("add"));
        assert_eq!(world.events, [Event::Print("capture".into())]);
    }
}

fn grants() -> EffectGrants {
    EffectGrants::default()
        .read("path")
        .read("denied")
        .write("version 1")
        .write("version 2")
        .write("disabled")
        .stdout()
}

#[test]
fn match_evaluates_subject_and_matching_guards_once_in_source_order() {
    let (_dir, entry) = fixture(
        r#"use worker (fetch)
type Outcome ← Found(String) | Missing
main(path) : String → String ←
  match Found(fetch(path))
    Missing if fetch("denied") = "" → "missing"
    Found(value) if fetch(path) = value → fetch("denied")
    Found(value) if fetch(path) ≠ value → value
    _ → fetch("denied")
"#,
    );
    let project = Project::load(&entry).unwrap();
    let linked = project.link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = grants();
    for mode in [Mode::Optimized, Mode::Reference] {
        let mut world = World::default();
        let policy = CapturePolicy::new(Metadata, Metadata, Metadata, Metadata);
        let mut coverage =
            OrderedScalarCoverage::new(&plan, mode, policy, Classification::Public).unwrap();
        let result = coverage
            .run(
                r#"["path"]"#,
                false,
                &mut EffectBindings::new(&mut world, &grants, &grants, &grants),
            )
            .unwrap();
        assert_eq!(result.0, "⟨result: \"version 1\"⟩");
        assert_eq!(world.events, [0; 3].map(|_| Event::Read("path".into())));
        assert_eq!(coverage.report().branches.len(), 3);
    }
}

#[test]
fn opaque_aliases_preserve_provider_order_and_scalar_coverage() {
    let (dir, entry) = fixture(
        r#"use bridge (Ticket, issue)
use worker (fetch)
main(enabled, path) : Bool × String → Ticket ←
  if enabled then issue(fetch(path), fetch(path)) else issue("skip", "skip")"#,
    );
    fs::write(
        dir.path().join("issuer.tes"),
        "pub opaque type Receipt ← Receipt(String, String)\n\
         pub make(a, b) : String × String → Receipt ← Receipt(a, b)",
    )
    .unwrap();
    fs::write(
        dir.path().join("bridge.tes"),
        "pub use issuer (Receipt as Ticket, make as issue)",
    )
    .unwrap();
    let project = Project::load(&entry).unwrap();
    let linked = project.link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let policy = CapturePolicy::new(Metadata, Metadata, Metadata, Metadata);
    let grants = grants();
    for mode in [Mode::Optimized, Mode::Reference] {
        let mut world = World::default();
        let mut coverage =
            OrderedScalarCoverage::new(&plan, mode, policy, Classification::Public).unwrap();
        assert!(
            coverage
                .run(
                    r#"[true, "path"]"#,
                    true,
                    &mut EffectBindings::new(&mut world, &grants, &grants, &grants)
                )
                .unwrap_err()
                .to_string()
                .contains("opaque")
        );
        assert!(world.events.is_empty());
        for input in [r#"[false, "denied"]"#, r#"[true, "path"]"#] {
            assert_eq!(
                coverage
                    .run(
                        input,
                        false,
                        &mut EffectBindings::new(&mut world, &grants, &grants, &grants)
                    )
                    .unwrap()
                    .0,
                "⟨result: <opaque Receipt>⟩"
            );
        }
        assert_eq!(
            world.events,
            vec![Event::Read("path".into()), Event::Read("path".into())]
        );
        let report = coverage.report();
        assert_eq!(report.branch_arms.reached, 2);
        assert_eq!(
            report
                .expression_sites
                .iter()
                .filter(|site| site.operation == "constructor")
                .map(|site| site.counts.attempts.value)
                .sum::<u64>(),
            2
        );
        assert_eq!(
            coverage
                .run(
                    r#"[true, "denied"]"#,
                    false,
                    &mut EffectBindings::new(&mut world, &grants, &grants, &grants)
                )
                .unwrap_err()
                .class,
            FailureClass::HostAbort
        );
        assert_eq!(world.events.last(), Some(&Event::Read("denied".into())));
    }
    fs::write(
        &entry,
        "use bridge (Ticket as Renamed)\nmain(path) : String → Renamed ← Renamed(path, path)",
    )
    .unwrap();
    assert!(
        Project::load(&entry)
            .unwrap_err()
            .contains("opaque type 'Receipt' is private")
    );
}

#[test]
fn plan_and_reference_preserve_committed_effects_and_first_failure() {
    use Event::*;
    let (_dir, entry) = fixture(APP);
    let project = Project::load(entry.to_str().unwrap()).unwrap();
    let linked = project.link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = grants();
    let explain = plan.explain();
    assert_eq!(explain.matches("[fs.read]").count(), 2, "{explain}");
    assert_eq!(explain.matches("[io.stdout]").count(), 2, "{explain}");
    assert_eq!(explain.matches("[fs.write]").count(), 1, "{explain}");
    assert!(explain.contains("selects region 0"), "{explain}");
    assert!(explain.contains("after success of"), "{explain}");
    for (input, expected) in [
        (
            r#"[true, 1, "path"]"#,
            vec![
                Read("path".into()),
                Read("path".into()),
                Print("version 1".into()),
                Print("version 1".into()),
                Write("version 1".into(), "version 2".into()),
            ],
        ),
        (
            r#"[false, 1, "denied"]"#,
            vec![
                Print("disabled".into()),
                Print("disabled".into()),
                Write("disabled".into(), "disabled".into()),
            ],
        ),
        (
            r#"[true, 0, "path"]"#,
            vec![
                Read("path".into()),
                Read("path".into()),
                Print("version 1".into()),
                Print("version 1".into()),
            ],
        ),
        (r#"[true, 1, "denied"]"#, vec![Read("denied".into())]),
    ] {
        let mut planned = World::default();
        let mut reference = World::default();
        let actual = plan.run(
            input,
            false,
            &mut EffectBindings::new(&mut planned, &grants, &grants, &grants),
        );
        assert_eq!(
            actual,
            plan.reference(
                input,
                false,
                &mut EffectBindings::new(&mut reference, &grants, &grants, &grants)
            )
        );
        assert_eq!(planned.events, reference.events);
        assert_eq!(planned.events, expected);
        let policy = CapturePolicy::new(Metadata, Metadata, Metadata, Metadata);
        assert!(
            OrderedScalarCoverage::new(&plan, Mode::Optimized, policy, Classification::Sensitive)
                .is_err()
        );
        for mode in [Mode::Optimized, Mode::Reference] {
            let mut covered = World::default();
            let mut coverage =
                OrderedScalarCoverage::new(&plan, mode, policy, Classification::Public).unwrap();
            assert_eq!(
                coverage.run(
                    input,
                    false,
                    &mut EffectBindings::new(&mut covered, &grants, &grants, &grants),
                ),
                actual
            );
            assert_eq!(covered.events, expected);
            let report = coverage.report();
            assert_eq!(report.branch_arms.raw, 4);
            for (operation, observed) in [
                (
                    "readText",
                    expected
                        .iter()
                        .filter(|event| matches!(event, Read(_)))
                        .count(),
                ),
                (
                    "printOrFail",
                    expected
                        .iter()
                        .filter(|event| matches!(event, Print(_)))
                        .count(),
                ),
                (
                    "writeText",
                    expected
                        .iter()
                        .filter(|event| matches!(event, Write(..)))
                        .count(),
                ),
            ] {
                let attempts: u64 = report
                    .expression_sites
                    .iter()
                    .filter(|site| site.operation == operation)
                    .map(|site| site.counts.attempts.value)
                    .sum();
                assert_eq!(attempts, observed as u64, "{operation} in {mode:?}");
            }
            if let Err(failure) = &actual {
                assert_eq!(report.entry_body.failure_classes[&failure.class].value, 1);
                assert_eq!(report.result_validation.attempts.value, 0);
            }
        }
        match input {
            r#"[true, 0, "path"]"# => {
                let failure = actual.unwrap_err();
                assert_eq!(failure.class, FailureClass::Arithmetic);
                assert_eq!(failure.operation.as_deref(), Some("quotient"));
                assert_eq!(failure.declaration.unwrap().line, 4);
                assert_eq!(failure.call.unwrap().line, 17);
            }
            r#"[true, 1, "denied"]"# => {
                let failure = actual.unwrap_err();
                assert_eq!(failure.class, FailureClass::HostAbort);
                assert_eq!(failure.operation.as_deref(), Some("readText"));
                assert!(
                    failure
                        .declaration
                        .unwrap()
                        .file
                        .unwrap()
                        .ends_with("worker.tes")
                );
                assert_eq!(failure.call.unwrap().line, 13);
            }
            r#"[true, 1, "path"]"# => assert_eq!(actual.unwrap().0, "⟨result: \"version 2\"⟩"),
            _ => assert_eq!(actual.unwrap().0, "⟨result: \"disabled\"⟩"),
        }
    }
}

#[test]
fn nested_control_and_strict_host_arguments_take_source_order() {
    let (_dir, entry) = fixture(
        r#"use worker (fetch)
use std.fs (writeText)

main(enabled, path)
  : Bool × String → Unit
  ←
    _ ← if enabled and (if enabled then fetch(path) = "version 1" else false) then () else ()
    writeText(fetch(path), fetch(path))
"#,
    );
    let project = Project::load(entry.to_str().unwrap()).unwrap();
    let linked = project.link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = grants();
    for (input, reads, path, text) in [
        (r#"[true, "path"]"#, 3, "version 2", "version 3"),
        (r#"[false, "path"]"#, 2, "version 1", "version 2"),
    ] {
        let mut planned = World::default();
        let mut reference = World::default();
        let actual = plan.run(
            input,
            true,
            &mut EffectBindings::new(&mut planned, &grants, &grants, &grants),
        );
        assert_eq!(
            actual,
            plan.reference(
                input,
                true,
                &mut EffectBindings::new(&mut reference, &grants, &grants, &grants)
            )
        );
        assert!(actual.is_ok());
        let mut expected = Vec::from_iter((0..reads).map(|_| Event::Read("path".into())));
        expected.push(Event::Write(path.into(), text.into()));
        assert_eq!(planned.events, expected);
        assert_eq!(reference.events, expected);
    }
}

#[test]
fn piped_text_is_evaluated_first_and_written_to_the_explicit_path() {
    let (_dir, entry) = fixture(
        "use worker (fetch)\nuse std.fs (writeText)\nmain(path) : String → Unit ← fetch(path) → writeText(fetch(path))\n",
    );
    let project = Project::load(entry.to_str().unwrap()).unwrap();
    let linked = project.link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = grants();
    let mut planned = World::default();
    let mut reference = World::default();
    let input = r#"["path"]"#;
    let actual = plan.run(
        input,
        true,
        &mut EffectBindings::new(&mut planned, &grants, &grants, &grants),
    );
    assert_eq!(
        actual,
        plan.reference(
            input,
            true,
            &mut EffectBindings::new(&mut reference, &grants, &grants, &grants)
        )
    );
    assert!(actual.is_ok());
    assert_eq!(planned.events, reference.events);
    assert_eq!(
        planned.events,
        vec![
            Event::Read("path".into()),
            Event::Read("path".into()),
            Event::Write("version 2".into(), "version 1".into()),
        ]
    );
}

#[test]
fn strict_selection_does_not_skip_a_failing_argument() {
    use Event::*;
    let (_dir, entry) = fixture(
        r#"use std.fs (writeText)
use worker (publish)

first(path) ←
  _ ← publish(path)
  1

main(path)
  : String → Unit
  ←
    _ ← where(true, first(path), quotient(1, 0))
    writeText(path, "later")
"#,
    );
    let project = Project::load(entry.to_str().unwrap()).unwrap();
    let linked = project.link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = grants();
    let mut planned = World::default();
    let mut reference = World::default();
    let error = plan
        .run(
            r#"["path"]"#,
            false,
            &mut EffectBindings::new(&mut planned, &grants, &grants, &grants),
        )
        .unwrap_err();
    assert_eq!(
        error,
        plan.reference(
            r#"["path"]"#,
            false,
            &mut EffectBindings::new(&mut reference, &grants, &grants, &grants)
        )
        .unwrap_err()
    );
    assert_eq!(error.class, FailureClass::Arithmetic);
    assert_eq!(error.operation.as_deref(), Some("quotient"));
    assert_eq!(planned.events, vec![Print("path".into())]);
    assert_eq!(reference.events, planned.events);
}

#[test]
fn both_provider_coverage_modes_execute_the_original_folded_branch() {
    let (_dir, entry) = fixture(
        "use std.io (printOrFail as print)\nmain(path) : String → Int ←\n  _ ← print(path)\n  if true then 6 × 7 else quotient(1, 0)\n",
    );
    let project = Project::load(entry.to_str().unwrap()).unwrap();
    let linked = project.link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    assert!(plan.explain().contains("folded if to 42"));
    let raw = r#"["path"]"#;
    let mut optimized = World::default();
    let output = EffectGrants::default().stdout();
    let expected = plan.run(
        raw,
        false,
        &mut EffectBindings::new(&mut optimized, &output, &output, &output),
    );
    assert_eq!(expected.as_ref().unwrap().0, "⟨result: 42⟩");
    for mode in [Mode::Optimized, Mode::Reference] {
        let mut world = World::default();
        let grants = CapturePolicy::new(Metadata, Metadata, Metadata, Metadata);
        let mut coverage =
            OrderedScalarCoverage::new(&plan, mode, grants, Classification::Public).unwrap();
        assert_eq!(
            coverage.run(
                raw,
                false,
                &mut EffectBindings::new(&mut world, &output, &output, &output)
            ),
            expected
        );
        assert_eq!(world.events, vec![Event::Print("path".into())]);
        let report = coverage.report();
        assert_eq!(
            report.branches[0]
                .arms
                .each_ref()
                .map(|arm| arm.taken.value),
            [1, 0]
        );
        for (operation, attempts) in [("multiply", 1), ("quotient", 0)] {
            let site = report
                .expression_sites
                .iter()
                .find(|site| site.operation == operation)
                .unwrap();
            assert_eq!(site.counts.attempts.value, attempts);
        }
    }
}

#[test]
fn cli_explains_provider_plans_and_requires_dispatch_at_setup() {
    let (_dir, entry) = fixture(APP);
    let cli = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_tessera"))
            .arg(args[0])
            .arg(&entry)
            .args(&args[1..])
            .output()
            .unwrap()
    };
    let plan = cli(&["plan", "--explain"]);
    assert!(
        plan.status.success(),
        "{}",
        String::from_utf8_lossy(&plan.stderr)
    );
    assert!(String::from_utf8_lossy(&plan.stdout).contains("[fs.write]"));
    let typed = cli(&["type"]);
    assert!(typed.status.success());
    assert_eq!(typed.stdout, plan.stdout);
    let failure = cli(&["run", "--json"]);
    assert!(!failure.status.success());
    let error: serde_json::Value = serde_json::from_slice(&failure.stderr).unwrap();
    assert_eq!(error["class"], "missing_provider", "{error}");
    assert_eq!(error["target"], "provider", "{error}");
    let native = cli(&[
        "build",
        "--backend",
        "rust",
        "-o",
        entry.with_extension("bin").to_str().unwrap(),
        "--json",
    ]);
    assert!(!native.status.success());
    let error: serde_json::Value = serde_json::from_slice(&native.stderr).unwrap();
    assert_eq!(error["class"], "unsupported_target", "{error}");
    assert_eq!(error["target"], "cpu", "{error}");
    assert!(!entry.with_extension("bin").exists());
}

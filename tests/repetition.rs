use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
use tessera::{
    ExecutionFailure, FailureClass,
    composite::Program,
    modules::{
        Capability, Duration, EffectBindings, EffectGrants, EffectProvider, Project, ProviderError,
        Timestamp,
    },
    random::{Distribution, Key, RandomError},
};

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[test]
fn results_and_plan_through_cli() {
    let path = fixture("ordered-repetition.tes");
    let cli = |command: &str, args: &[&str], input: &str| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .arg(command)
            .arg(&path)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };
    for (input, expected) in [
        (
            "[[],0]",
            "⟨total: 0, prefixes: [], iterations: 10, bounded: 0⟩",
        ),
        (
            "[[2,3],2]",
            "⟨total: 5, prefixes: [2, 5], iterations: 12, bounded: 5⟩",
        ),
        (
            "[[2,3,10],1]",
            "⟨total: 15, prefixes: [2, 5, 15], iterations: 11, bounded: 5⟩",
        ),
    ] {
        let output = cli("run", &[], input);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), expected);
    }
    let typed = cli("type", &[], "");
    assert!(
        typed.status.success(),
        "{}",
        String::from_utf8_lossy(&typed.stderr)
    );
    let typed = String::from_utf8(typed.stdout).unwrap();
    assert!(typed.contains("repeat region 0"), "{typed}");
    assert!(typed.contains("during each step of"), "{typed}");
    let negative = cli("run", &["--json"], "[[],-1]");
    assert!(!negative.status.success());
    let error: serde_json::Value = serde_json::from_slice(&negative.stderr).unwrap();
    assert_eq!(error["class"], "precondition", "{error}");
    assert_eq!(error["operation"], "iterate", "{error}");
}

#[derive(Default)]
struct World(Vec<String>);

impl EffectProvider for World {
    fn supports(&self, cap: Capability) -> bool {
        matches!(
            cap,
            Capability::ReadText
                | Capability::Stdout
                | Capability::RandomSystem
                | Capability::WallClock
                | Capability::Timer
        )
    }

    fn read_text(&mut self, path: &str) -> Result<String, ProviderError> {
        self.0.push(format!("read {path}"));
        if path == "abort" {
            Err(tessera::ExecutionFailure::new(
                FailureClass::HostAbort,
                "readText",
                "fixture abort",
            )
            .into())
        } else {
            Ok(format!("text {path}"))
        }
    }

    fn print(&mut self, text: &str) -> Result<(), ProviderError> {
        self.0.push(format!("print {text}"));
        Ok(())
    }

    fn system_seed(&mut self) -> Result<Result<u64, RandomError>, ExecutionFailure> {
        self.0.push("seed".into());
        Ok(Ok(17))
    }

    fn wall_now(&mut self) -> Result<Timestamp, ProviderError> {
        self.0.push("wall".into());
        Ok(Timestamp::from_unix_nanos(0))
    }

    fn sleep(&mut self, duration: Duration) -> Result<(), ProviderError> {
        self.0.push(format!("sleep {}", duration.as_nanos()));
        Ok(())
    }
}

#[test]
fn nested_matches_share_the_repetition_order_for_time_and_random() {
    let project = Project::load(fixture("ordered-repetition-clock-random.tes")).unwrap();
    let linked = project.link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let granted = EffectGrants::default()
        .stdout()
        .random_system()
        .wall_clock()
        .timer();
    let without_timer = EffectGrants::default()
        .stdout()
        .random_system()
        .wall_clock();
    let draw = Key::new(17)
        .prepare(Distribution::UniformI64 {
            lower: 1,
            upper: 10,
        })
        .unwrap();
    let total = draw.at(2).unwrap() + draw.at(3).unwrap();
    for (grants, events, permitted) in [
        (
            &granted,
            vec![
                "seed",
                "wall",
                "sleep 2",
                "print step",
                "seed",
                "wall",
                "sleep 3",
                "print other",
            ],
            true,
        ),
        (&without_timer, vec!["seed", "wall"], false),
    ] {
        let mut planned = World::default();
        let mut reference = World::default();
        let raw = "[[2,3,0,5]]";
        let actual = plan.run(
            raw,
            false,
            &mut EffectBindings::new(&mut planned, grants, grants, grants),
        );
        let expected = plan.reference(
            raw,
            false,
            &mut EffectBindings::new(&mut reference, grants, grants, grants),
        );
        assert_eq!(actual, expected);
        assert_eq!(planned.0, events);
        assert_eq!(reference.0, events);
        if permitted {
            assert_eq!(actual.unwrap().0, format!("⟨result: {total}⟩"));
        } else {
            let failure = actual.unwrap_err();
            assert_eq!(failure.class, FailureClass::HostOperation);
            assert_eq!(failure.operation.as_deref(), Some("sleep"));
        }
    }
}

#[test]
fn repetition_cannot_disclose_classified_cardinality_or_state() {
    for (result, body, operation) in [
        ("Int", "fold(step, 0, xs)", "fold"),
        ("Seq Int", "scan(step, 0, xs)", "scan"),
        ("Int", "foldWhile(stop, 0, xs)", "foldWhile"),
        ("Unit", "for item in xs\n  ()", "for"),
        ("Int", "iterate(increment, length(xs), 0)", "iterate"),
    ] {
        let source = format!(
            "main : Seq (Secret String) → {result}\n\
             step(total, item) ← total + 1\n\
             stop(total, item) ← Stop(total)\n\
             increment(total) ← total + 1\n\
             main(xs) ← {body}"
        );
        let error = Program::parse(&source)
            .err()
            .expect("classified traversal must fail");
        assert!(
            error.contains(&format!("{operation} cannot disclose Secret")),
            "{error}"
        );
    }
    let source = concat!(
        "main : Seq (Secret String) × Seq Int → Unit\n",
        "stop(state, item) ← Stop(state)\n",
        "main(seed, xs) ←\n",
        "  _ ← foldWhile(stop, seed, xs)\n",
        "  ()\n",
    );
    let error = Program::parse(source)
        .err()
        .expect("classified transition must fail");
    assert!(
        error.contains("foldWhile cannot disclose Secret"),
        "{error}"
    );
    let source = concat!(
        "main : () → Transition (Seq (Secret String))\n",
        "hold(state) ← state\n",
        "main() ← iterate(hold, 1, Stop([]))\n",
    );
    let program = Program::parse(source).unwrap();
    for (inspect, operation) in [(false, "result"), (true, "inspect")] {
        let error = program.run_scalars("", inspect).unwrap_err();
        assert_eq!(error.class, FailureClass::Diagnostic);
        assert_eq!(error.operation.as_deref(), Some(operation));
        assert!(error.message.contains("cannot disclose Secret"));
    }
}

#[test]
fn transition_cannot_make_an_instant_serializable() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    std::fs::write(
        &entry,
        concat!(
            "use std.time (monotonicNow)\n",
            "main() : () → String ←\n",
            "  timestamp ← monotonicNow()\n",
            "  serializeSorted(mapFromEntries([(1, Stop(timestamp))]))\n",
        ),
    )
    .unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    let error = linked
        .ordered_plan()
        .err()
        .expect("monotonic instants cannot be serialized");
    assert!(
        error.contains("serializeSorted") && error.contains("Transition Instant"),
        "{error}"
    );
}

#[test]
fn optimized_and_reference_commit_only_ordered_steps() {
    let project = Project::load(fixture("ordered-repetition-effects.tes")).unwrap();
    let linked = project.link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default()
        .stdout()
        .read("a")
        .read("stop")
        .read("abort")
        .read("");
    for (input, events, failure) in [
        (r#"[true, []]"#, vec!["print done"], None),
        (
            r#"[false, ["a", "stop", ""]]"#,
            vec![
                "print fold",
                "print a",
                "print stop",
                "read a",
                "print text a",
                "read stop",
                "print text stop",
                "read ",
                "print text ",
                "print done",
            ],
            None,
        ),
        (
            r#"[true, ["a", "", "stop"]]"#,
            vec!["print a", "print "],
            Some((FailureClass::Arithmetic, "quotient", 6, Some(10))),
        ),
        (
            r#"[true, ["stop", "abort", "a"]]"#,
            vec!["print stop", "read stop", "print text stop", "read abort"],
            Some((FailureClass::HostAbort, "readText", 12, None)),
        ),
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
        assert_eq!(planned.0, events);
        assert_eq!(reference.0, events);
        if let Some((class, operation, declaration, call)) = failure {
            let failure = actual.unwrap_err();
            assert_eq!(failure.class, class);
            assert_eq!(failure.operation.as_deref(), Some(operation));
            assert_eq!(failure.declaration.unwrap().line, declaration);
            assert_eq!(failure.call.map(|span| span.line), call);
        } else {
            assert!(actual.is_ok());
        }
    }
}

#[test]
fn propagation_exits_the_enclosing_function_across_both_loops() {
    let path = fixture("ordered-repetition-propagation.tes");
    let linked = Project::load(&path).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().stdout();
    for (input, events, output) in [
        (
            "[[[2],[],[1]]]",
            vec![
                "print step",
                "print batch",
                "print batch",
                "print step",
                "print batch",
                "print done",
            ],
            Some("⟨result: Ok(())⟩"),
        ),
        (
            "[[[2],[-1,0],[1]]]",
            vec!["print step", "print batch", "print step"],
            Some("⟨result: Err(\"stop\")⟩"),
        ),
        (
            "[[[2],[0,-1],[1]]]",
            vec!["print step", "print batch", "print step"],
            None,
        ),
    ] {
        let mut world = World::default();
        let mut reference = World::default();
        let result = plan.run(
            input,
            false,
            &mut EffectBindings::new(&mut world, &grants, &grants, &grants),
        );
        assert_eq!(
            result,
            plan.reference(
                input,
                false,
                &mut EffectBindings::new(&mut reference, &grants, &grants, &grants)
            )
        );
        assert_eq!(world.0, events);
        assert_eq!(reference.0, events);
        if let Some(output) = output {
            assert_eq!(result.unwrap().0, output);
        } else {
            let error = result.unwrap_err();
            assert_eq!(error.class, FailureClass::Arithmetic);
            assert_eq!(error.operation.as_deref(), Some("quotient"));
        }
    }
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("effects")
        .arg(path)
        .arg("--json")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let effects: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let main = effects
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "main")
        .unwrap();
    assert_eq!(
        main["effects"]["inferred"],
        serde_json::json!(["io.stdout"])
    );
    assert_eq!(main["effects"]["unresolved_callback"], false);
    assert!(
        main["effects"]["checked_failures"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("arithmetic"))
    );
}

#[test]
fn scoped_callbacks_capture_each_loop_item_and_keep_early_exits_local() {
    let path = fixture("ordered-repetition-lambda.tes");
    let linked = Project::load(&path).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().stdout();
    for (input, events, output) in [
        (
            "[[[2,1],[1]],3]",
            vec![
                "print tryFold returned",
                "print group 6",
                "print tryFold returned",
                "print group 2",
                "print done",
            ],
            Some("⟨result: Ok(())⟩"),
        ),
        (
            "[[[2],[3,0],[1]],3]",
            vec![
                "print tryFold returned",
                "print group 1",
                "print tryFold returned",
            ],
            Some("⟨result: Err(\"stop\")⟩"),
        ),
        (
            "[[[2],[0,3],[1]],3]",
            vec!["print tryFold returned", "print group 1"],
            None,
        ),
    ] {
        let mut planned = World::default();
        let mut reference = World::default();
        let result = plan.run(
            input,
            false,
            &mut EffectBindings::new(&mut planned, &grants, &grants, &grants),
        );
        assert_eq!(
            result,
            plan.reference(
                input,
                false,
                &mut EffectBindings::new(&mut reference, &grants, &grants, &grants)
            )
        );
        assert_eq!(planned.0, events);
        assert_eq!(reference.0, events);
        if let Some(output) = output {
            assert_eq!(result.unwrap().0, output);
        } else {
            let failure = result.unwrap_err();
            assert_eq!(failure.class, FailureClass::Arithmetic);
            assert_eq!(failure.operation.as_deref(), Some("quotient"));
        }
    }
}

#[test]
fn direct_and_partially_applied_lambdas_use_lexical_capture() {
    let plan = Program::parse(concat!(
        "main : Seq Int × Int → ⟨folded: Int ∥ scanned: Seq Int⟩\n",
        "main(xs, weight) ←\n",
        "  weighted ← (scale, state, item) ↦ state + scale × item + weight\n",
        "  step ← weighted(2)\n",
        "  ⟨folded: fold(step, 0, xs) ∥ scanned: xs → scan((state, item) ↦ state + weight × item, 0)⟩\n",
    )).unwrap();
    assert_eq!(
        plan.run_scalars("[[2,3],5]", false).unwrap().0,
        "⟨folded: 20, scanned: [10, 25]⟩",
    );
}

#[test]
fn map_inside_fold_keeps_callback_effects_and_the_first_failure() {
    let path = fixture("ordered-repetition-map.tes");
    let project = Project::load(&path).unwrap();
    let linked = project.link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default()
        .stdout()
        .read("a")
        .read("b")
        .read("abort")
        .read("late");
    for (input, events, fails) in [
        (
            r#"[[["a"],["b"]]]"#,
            vec![
                "read a",
                "print batch",
                "read b",
                "print batch",
                "print done",
            ],
            false,
        ),
        (
            r#"[[["a"],["b","abort","late"],["late"]]]"#,
            vec!["read a", "print batch", "read b", "read abort"],
            true,
        ),
    ] {
        let mut world = World::default();
        let mut reference = World::default();
        let result = plan.run(
            input,
            false,
            &mut EffectBindings::new(&mut world, &grants, &grants, &grants),
        );
        assert_eq!(
            result,
            plan.reference(
                input,
                false,
                &mut EffectBindings::new(&mut reference, &grants, &grants, &grants)
            )
        );
        assert_eq!(world.0, events);
        assert_eq!(reference.0, events);
        if fails {
            let failure = result.unwrap_err();
            assert_eq!(failure.class, FailureClass::HostAbort);
            assert_eq!(failure.operation.as_deref(), Some("readText"));
        } else {
            assert_eq!(result.unwrap().0, "⟨result: 12⟩");
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let body = std::fs::read_to_string(path).unwrap();
    let narrow = dir.path().join("main.tes");
    std::fs::write(&narrow, body.replace("    fs.read\n", "")).unwrap();
    let error = Project::load(narrow).unwrap_err();
    assert!(
        error.contains("effects bound") && error.contains("fs.read") && error.contains("readText"),
        "{error}"
    );
}

#[test]
fn checks_dynamic_state_shape_before_accepting_the_next_state() {
    let source = concat!(
        "main : Vec Int 2 × Seq (Vec Int _) → Vec Int 2\n",
        "replace(state, next) ← next\n",
        "main(seed, items) ← fold(replace, seed, items)\n",
    );
    let plan = Program::parse(source).unwrap();
    assert_eq!(
        plan.run_scalars("[[2,3],[[4,5]]]", false).unwrap().0,
        "⟨result: [4, 5]⟩"
    );
    let error = plan.run_scalars("[[2,3],[[4],[5,6]]]", false).unwrap_err();
    assert_eq!(error.class, FailureClass::Precondition);
    assert_eq!(error.operation.as_deref(), Some("fold"));
    assert!(
        error
            .message
            .contains("shape [1] does not match expected [2]"),
        "{error}"
    );
}

#[test]
fn static_checks_include_unused_callbacks_and_body() {
    for (source, expected) in [
        (
            "main : Seq Int → Int\nstep(s, x) ← true\nmain(xs) ← fold(step, 0, xs)",
            "state type must be invariant",
        ),
        (
            "main : Seq Int → Int\nstep(s, x) ← s\nmain(xs) ← foldWhile(step, 0, xs)",
            "must return Continue(state) or Stop(state)",
        ),
        (
            "main : () → Int\nstep(s) ← s\nmain() ← iterate(step, true, 0)",
            "needs an Int count",
        ),
        (
            "main : Seq Int → Int\nstep(s) ← s\nmain(xs) ← fold(step, 0, xs)",
            "must take 2 remaining",
        ),
        (
            "main : Seq Int → Unit\nmain(xs) ←\n  for x in xs\n    x",
            "body must return Unit",
        ),
    ] {
        let error = Program::parse(source).err().expect("invalid repetition");
        assert!(error.contains(expected), "{source}: {error}");
    }
}

#[test]
fn dense_cells_partial_steps_and_nested_loops() {
    let source = concat!(
        "main : Matrix Int 2 2 → Int\n",
        "advance(k, state, row) ← state + k × row[0]\n",
        "main(rows) ←\n",
        "  for row in rows\n",
        "    for n in row\n",
        "      _ ← quotient(1, n)\n",
        "      ()\n",
        "  fold(advance(2), 0, rows)\n",
    );
    let plan = Program::parse(source).unwrap();
    assert_eq!(
        plan.run_scalars("[[[2,1],[3,1]]]", false).unwrap().0,
        "⟨result: 10⟩"
    );
    let error = plan.run_scalars("[[[2,1],[3,0]]]", false).unwrap_err();
    assert_eq!(error.operation.as_deref(), Some("quotient"));
    assert_eq!(
        plan.rust()
            .unwrap()
            .matches("for index in 0..count")
            .count(),
        3
    );
}

#[path = "support/builds.rs"]
mod builds;

use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

use tessera::{
    FailureClass,
    composite::Program,
    modules::{EffectBindings, EffectGrants, Project, VirtualProvider},
};

#[test]
fn nullary_cpu_entry_matches_interpreter_for_products_and_variants() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("main.tes"),
        include_str!("fixtures/application/nullary-main.tes"),
    )
    .unwrap();
    let plain = cli(root, &["run", "main.tes"], "");
    assert!(plain.status.success(), "{plain:?}");
    assert_eq!(
        String::from_utf8_lossy(&plain.stdout).trim(),
        "⟨result: (49, Both(7, 42))⟩"
    );
    for backend in builds::backends() {
        let build = cli(
            root,
            &["build", "--backend", backend, "main.tes", "-o", backend],
            "",
        );
        assert!(build.status.success(), "{build:?}");
        let native = run(&mut Command::new(root.join(backend)), "");
        assert!(native.status.success(), "{native:?}");
        assert_eq!(native.stdout, plain.stdout);
        for failure in [
            cli(root, &["run", "main.tes", "--json"], "1"),
            run(Command::new(root.join(backend)).arg("--json"), "1"),
        ] {
            assert!(!failure.status.success(), "{failure:?}");
            let detail: serde_json::Value = serde_json::from_slice(&failure.stderr).unwrap();
            assert_eq!(detail["class"], "precondition");
            assert_eq!(detail["operation"], "input");
        }
    }
}

#[test]
fn host_text_crosses_into_a_checked_ranked_helper() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let entry = root.join("main.tes");
    let source = include_str!("fixtures/application/host-array.tes");
    fs::write(&entry, source).unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    assert!(plan.explain().contains("array call measure"));
    let grants = EffectGrants::default().read("notes").stdout();
    for reference in [false, true] {
        let mut world = VirtualProvider::default().with_file("notes", "one two");
        let mut bindings = EffectBindings::new(&mut world, &grants, &grants, &grants);
        let (result, warnings) = if reference {
            plan.reference(r#"["notes"]"#, false, &mut bindings)
        } else {
            plan.run_entry(r#"["notes"]"#, false, &mut bindings)
        }
        .unwrap();
        assert_eq!(result, "⟨result: ([9, 1], 10)⟩");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(world.stdout(), "measured 10\n");
    }
    let build = cli(
        root,
        &[
            "build",
            "--backend",
            "rust",
            "main.tes",
            "-o",
            "native",
            "--json",
        ],
        "",
    );
    if cfg!(all(
        target_os = "linux",
        target_env = "gnu",
        target_arch = "x86_64"
    )) {
        assert!(build.status.success(), "{build:?}");
        if let Err(error) = tessera::modules::DirectoryProvider::open_root(root) {
            assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
        } else {
            fs::write(root.join("notes"), "one two").unwrap();
            let native = run(
                Command::new(root.join("native")).current_dir(root).args([
                    "--fs-root=.",
                    "--read=notes",
                    "--stdout",
                ]),
                r#"["notes"]"#,
            );
            assert!(native.status.success(), "{native:?}");
            assert_eq!(
                native.stdout,
                "measured 10\n⟨result: ([9, 1], 10)⟩\n".as_bytes()
            );
        }
    } else {
        assert!(!build.status.success(), "{build:?}");
        assert!(!root.join("native").exists());
        let detail: serde_json::Value = serde_json::from_slice(&build.stderr).unwrap();
        assert_eq!(detail["class"], "unsupported_target");
    }

    let wrong = source
        .replace(
            "  counts ←",
            r#"  _ ← print("too early")
  counts ←"#,
        )
        .replace("[counts, [0, 1]] → measure", "text → measure");
    fs::write(&entry, wrong).unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    let message = linked.ordered_plan().err().expect("reject at planning");
    assert!(
        message.contains(
            "array crossing to measure: argument 1 expects a dense Int array, got String"
        ),
        "{message}"
    );
    let output = run(
        Command::new(env!("CARGO_BIN_EXE_tessera"))
            .current_dir(root)
            .args(["run", "main.tes", "unopened-input", "--stdout"]),
        "",
    );
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("array crossing to measure"),
        "{output:?}"
    );

    let effect_inside = source.replace("  totals ←", "  _ ← print(\"inside helper\")\n  totals ←");
    fs::write(&entry, effect_inside).unwrap();
    let message = match Project::load(&entry).unwrap().link() {
        Ok(_) => panic!("a ranked helper cannot dispatch host operations"),
        Err(message) => message,
    };
    assert!(
        message.contains("crossing into array helper 'measure' requires a pure graph"),
        "{message}"
    );
}

#[test]
fn pure_text_to_array_pipeline_matches_native_cpu() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("main.tes"),
        include_str!("fixtures/application/text-array.tes"),
    )
    .unwrap();
    for backend in builds::backends() {
        let build = cli(
            root,
            &["build", "--backend", backend, "main.tes", "-o", backend],
            "",
        );
        assert!(build.status.success(), "{build:?}");
        for (input, expected) in [
            (r#"["one two"]"#, "⟨result: ([9, 1], 10)⟩"),
            (r#"["é\u202f\uD83D\uDE00"]"#, "⟨result: ([5, 1], 6)⟩"),
            (r#"[""]"#, "⟨result: ([0, 1], 1)⟩"),
        ] {
            let interpreter = cli(root, &["run", "main.tes"], input);
            let native = run(&mut Command::new(root.join(backend)), input);
            assert!(interpreter.status.success(), "{interpreter:?}");
            assert!(native.status.success(), "{native:?}");
            assert_eq!(native.stdout, interpreter.stdout);
            assert_eq!(String::from_utf8_lossy(&native.stdout).trim(), expected);
        }
        let input = r#"["unpaired \uD800"]"#;
        for output in [
            cli(root, &["run", "main.tes", "--json"], input),
            run(Command::new(root.join(backend)).arg("--json"), input),
        ] {
            assert!(!output.status.success(), "{output:?}");
            let detail: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
            assert_eq!(detail["class"], "precondition");
            assert_eq!(detail["operation"], "input");
            assert!(output.stdout.is_empty());
        }
    }
}

#[test]
fn pure_mixed_native_preserves_dynamic_shape_failure() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("main.tes"),
        "pairSum(xs: Vec Int 2) → Int ← sum(xs)\n\
         main(text: String) → Int ←\n  \
           n ← length(text)\n  \
           values ← if n = 0 then [n] else [n, n]\n  \
           values → pairSum\n",
    )
    .unwrap();
    for backend in builds::backends() {
        let build = cli(
            root,
            &["build", "--backend", backend, "main.tes", "-o", backend],
            "",
        );
        assert!(build.status.success(), "{build:?}");
        let input = r#"[""]"#;
        let outputs = [
            cli(root, &["run", "main.tes", "--json"], input),
            run(Command::new(root.join(backend)).arg("--json"), input),
        ];
        let details = outputs.map(|output| {
            assert!(!output.status.success(), "{output:?}");
            assert!(output.stdout.is_empty(), "{output:?}");
            serde_json::from_slice::<serde_json::Value>(&output.stderr).unwrap()
        });
        for key in ["class", "operation", "declaration", "call"] {
            assert_eq!(details[0][key], details[1][key], "{details:?}");
        }
        assert_eq!(details[0]["class"], "precondition");
        assert_eq!(details[0]["operation"], "array_call_shape");
    }
}

/// Its cells cross as `Real` values, however the type is called (bn-3vmks).
#[test]
fn a_stock_build_calls_a_float_helper_beside_text() {
    for element in ["F64", "F32"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let source = "scale(rows: Matrix E n k, by: Vec E k) → (Matrix E n k, Vec E n, E) ←
  scaled ← rows * by
  (scaled, scaled → sumAxis(1), scaled → sum)
main(rows: Matrix E _ _, by: Vec E _, name: String) → (Matrix E _ _, Vec E _, E, String) ←
  (scaled, each, all) ← scale(rows, by)
  (scaled, each, all, name)
";
        fs::write(
            root.join("main.tes"),
            source.replace(" E", &format!(" {element}")),
        )
        .unwrap();
        for backend in builds::backends() {
            let build = ["build", "--backend", backend, "main.tes", "-o", backend];
            let build = cli(root, &build, "");
            assert!(build.status.success(), "{element}: {build:?}");
            for input in [
                r#"[[[1, 2.5], [-0.0, 4]], [2, 0.1], "a"]"#,
                r#"[[[1, 2]], [1, 2, 3], "a"]"#,
                r#"[[[1, 2], [3, 3e38]], [1, 1e300], "a"]"#,
                r#"[[[1, 2], [3, 3e38]], [1, 3e38], "a"]"#,
            ] {
                let interpreter = cli(root, &["run", "main.tes", "--json"], input);
                let native = run(Command::new(root.join(backend)).arg("--json"), input);
                assert_eq!(native.status.code(), interpreter.status.code(), "{input}");
                assert_eq!(native.stdout, interpreter.stdout, "{input}");
                let [expected, failure] = [interpreter, native].map(|output| {
                    let mut failure: serde_json::Value =
                        serde_json::from_slice(&output.stderr).unwrap_or_default();
                    // `run` repeats the declaration and the call below the message.
                    if let Some(message) = failure["message"].as_str() {
                        failure["message"] = message.lines().next().into();
                    }
                    failure
                });
                assert_eq!(failure, expected, "{element} {input}");
            }
        }
    }
}

#[test]
fn product_extents_are_rejected_before_host_effects_at_the_crossing() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("main.tes"),
        "use std.io (printOrFail as print)\n\
         compute(left: Matrix Int b c,right: Vec Int b*c) → Vec Int b*c ← right\n\
         main() → Vec Int _ ←\n  \
           _ ← print(\"before\")\n  \
           compute([[1, 2], [3, 4]], [5, 6, 7])\n",
    )
    .unwrap();
    let output = cli(dir.path(), &["run", "main.tes", "--stdout"], "");
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("product extents are unsupported at the scalar boundary"),
        "{output:?}"
    );
}

#[test]
fn dynamic_array_guard_stops_later_effects() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    fs::write(
        &path,
        r#"use std.io (printOrFail as print)
dot(a: Vec Int n,b: Vec Int n) → Int ← sum(a × b)
main(a: Seq Int,b: Seq Int) → Int ←
  ab ← stack(b) → dot(stack(a), _)
  _ ← print("computed")
  ab
"#,
    )
    .unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let mut world = VirtualProvider::default();
    let grants = EffectGrants::default().stdout();
    let mut bindings = EffectBindings::new(&mut world, &grants, &grants, &grants);
    let failure = plan.run("[[1, 2], [3]]", false, &mut bindings).unwrap_err();
    assert_eq!(failure.class, FailureClass::Precondition);
    assert_eq!(failure.operation.as_deref(), Some("array_call_shape"));
    assert_eq!(failure.declaration.unwrap().line, 2);
    assert_eq!(failure.call.unwrap().line, 4);
    assert_eq!(
        plan.run("[[1, 2], [3, 4]]", false, &mut bindings)
            .unwrap()
            .0,
        "⟨result: 11⟩"
    );
    assert_eq!(world.stdout(), "computed\n");
}

#[test]
fn parallel_ranked_calls_preserve_first_failure_and_committed_output() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    fs::write(
        &path,
        r#"use std.io (printOrFail)
dot(a: Vec I64 n,b: Vec I64 n) → I64 ← sum(a × b)
score(row) ← dot(stack(row), [2, 3])
main(rows: Seq (Seq I64)) → Seq I64 ←
  _ ← printOrFail("start")
  scores ← rows → parMap(score)
  _ ← printOrFail("end")
  scores
"#,
    )
    .unwrap();
    let linked = Project::load(path).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().stdout();
    for (raw, class) in [
        (
            "[[[1,2],[1],[9223372036854775807,0]]]",
            FailureClass::Precondition,
        ),
        (
            "[[[1,2],[9223372036854775807,0],[1]]]",
            FailureClass::Arithmetic,
        ),
    ] {
        let run = |reference| {
            let mut world = VirtualProvider::default();
            let mut bindings = EffectBindings::new(&mut world, &grants, &grants, &grants);
            let failure = if reference {
                plan.reference(raw, false, &mut bindings)
            } else {
                plan.run(raw, false, &mut bindings)
            }
            .unwrap_err();
            assert_eq!(world.stdout(), "start\n");
            assert_eq!(failure.class, class);
            failure
        };
        assert_eq!(run(false), run(true));
    }
}

#[test]
fn fixed_dense_scalar_helpers_keep_their_existing_collection_operations() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("main.tes"),
        "order(xs: Vec Int 2) → Vec Int 2 ← sort(xs)\n\
         main(xs: Seq Int) → Vec Int 2 ← stack(xs) → order\n",
    )
    .unwrap();
    let output = cli(dir.path(), &["run", "main.tes"], "[[2, 1]]");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "⟨result: [1, 2]⟩"
    );
}

fn cli(root: &Path, args: &[&str], input: &str) -> std::process::Output {
    run(
        Command::new(env!("CARGO_BIN_EXE_tessera"))
            .current_dir(root)
            .args(args),
        input,
    )
}

fn run(command: &mut Command, input: &str) -> std::process::Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A program that rejects its source exits without reading its input.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

#[test]
fn linked_applications_reach_the_interpreter_and_cpu_build() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("projection.tes"),
        include_str!("fixtures/array-helpers/projection.tes"),
    )
    .unwrap();
    fs::write(
        root.join("callbacks.tes"),
        include_str!("fixtures/application/callbacks.tes"),
    )
    .unwrap();
    fs::write(
        root.join("biases.tes"),
        include_str!("fixtures/application/biases.tes"),
    )
    .unwrap();
    for (kernel, source, input, expected) in [
        (
            "closures",
            include_str!("fixtures/application/closures.tes"),
            "4",
            "⟨result: 35⟩",
        ),
        (
            "scalars",
            include_str!("fixtures/application/scalars.tes"),
            "4",
            "⟨result: 523⟩",
        ),
        (
            "vectors",
            include_str!("fixtures/application/vectors.tes"),
            "9 2 8 1 4",
            "⟨named: [1, 2, 4], direct: [1, 2, 4], partial: [1, 2, 4], total: 29⟩",
        ),
        (
            "arrays",
            include_str!("fixtures/application/arrays.tes"),
            "1 0 0 1 2 3 1 2 3 4 5 6",
            "⟨direct: [[7, 11], [16, 23]], partial: [[7, 11], [16, 23]], piped: [[7, 11], [16, 23]]⟩",
        ),
    ] {
        fs::write(root.join("main.tes"), source).unwrap();
        for args in [&["run", "main.tes"][..], &["inspect", "main.tes"][..]] {
            let output = cli(root, args, input);
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                String::from_utf8_lossy(&output.stdout).contains(expected),
                "{output:?}"
            );
        }
        if kernel == "arrays" {
            let output = cli(root, &["plan", "main.tes"], "");
            assert!(output.status.success(), "{output:?}");
            let plan = String::from_utf8(output.stdout).unwrap();
            assert_eq!(
                plan.matches("CPU forward shares call 1").count(),
                2,
                "{plan}"
            );
        }
        let output = cli(
            root,
            &["build", "--backend", "rust", "main.tes", "-o", kernel],
            "",
        );
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let output = run(&mut Command::new(root.join(kernel)), input);
        assert!(output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stdout).contains(expected),
            "{output:?}"
        );
    }
}

#[test]
fn capture_initializer_runs_once_and_keeps_its_definition() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    let helper = dir.path().join("capture.tes");
    fs::write(
        &helper,
        "use std.io (printOrFail as print)
pub make(message, divisor) ←
  _ ← print(message)
  k ← quotient(12, divisor)
  x ↦ x × k
",
    )
    .unwrap();
    fs::write(
        &entry,
        "use capture (make)
main(divisor: Int) → Int ←
  multiplier ← make(\"once\", divisor)
  multiplier(2) + multiplier(3)
",
    )
    .unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    let program = linked.ordered_plan().unwrap().unwrap();
    let mut world = VirtualProvider::default();
    let grants = EffectGrants::default().stdout();
    let mut bindings = EffectBindings::new(&mut world, &grants, &grants, &grants);
    assert_eq!(
        program.run("3", false, &mut bindings).unwrap().0,
        "⟨result: 20⟩"
    );
    assert_eq!(world.stdout(), "once\n");
    let mut bindings = EffectBindings::new(&mut world, &grants, &grants, &grants);
    let failure = program.run("0", false, &mut bindings).unwrap_err();
    let declaration = failure.declaration.unwrap();
    assert_eq!(declaration.file.as_deref(), Some(helper.as_path()));
    assert_eq!(declaration.line, 4);
    let call = failure.call.unwrap();
    assert_eq!(call.file.as_deref(), Some(entry.as_path()));
    assert_eq!(call.line, 3);
}

#[test]
fn functions_cannot_escape_as_runtime_data() {
    let program = "main : Int → Int\nmain(x) ← ⟨escaped: y ↦ x + y⟩";
    let error = Program::parse(program).err().unwrap();
    assert!(error.contains("lambda expects 1 arguments"), "{error}");
}

#[test]
fn scoped_borrow_cannot_be_used_to_return_a_closure() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(
        &entry,
        "main(path: String) → Int ←
  escaped ← withFile(path, file ↦ x ↦ readUpTo(x, file))
  escaped(80)
",
    )
    .unwrap();
    let error = cli(dir.path(), &["run", "main.tes"], "\"input.txt\"");
    assert!(!error.status.success(), "{error:?}");
    let stderr = String::from_utf8_lossy(&error.stderr);
    assert!(stderr.contains("withFile"), "{stderr}");
}

#[test]
fn cpu_specializes_code_independently_of_captured_and_repeated_values() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = include_str!("fixtures/application/specializations.tes");
    fs::write(root.join("main.tes"), source).unwrap();
    let output = cli(root, &["plan", "main.tes"], "");
    assert!(output.status.success(), "{output:?}");
    let plan = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        plan.matches("CPU code specialization 1 at").count(),
        2,
        "{plan}"
    );
    assert_eq!(
        plan.matches("CPU code specialization 2 at").count(),
        2,
        "{plan}"
    );
    assert_eq!(
        plan.matches("CPU forward shares call 1").count(),
        1,
        "{plan}"
    );
    let rust = Project::load(root.join("main.tes"))
        .unwrap()
        .link()
        .unwrap()
        .composite_program()
        .unwrap()
        .rust()
        .unwrap();
    assert_eq!(rust.matches("fn helper_").count(), 2);
    assert_eq!(rust.matches("=helper_").count(), 4);

    let output = cli(
        root,
        &["build", "--backend", "rust", "main.tes", "-o", "kernel"],
        "",
    );
    assert!(output.status.success(), "{output:?}");
    let input = "2 3 5";
    let baseline = cli(root, &["run", "main.tes"], input);
    let native = run(&mut Command::new(root.join("kernel")), input);
    assert!(
        baseline.status.success() && native.status.success(),
        "{baseline:?} {native:?}"
    );
    assert_eq!(native.stdout, baseline.stdout);
    let result = String::from_utf8(native.stdout).unwrap();
    assert!(
        result.contains(
            "⟨first: [[10]], second: [[15]], same: [[4]], different: [[6]], reused: [[4]]⟩"
        ),
        "{result}"
    );

    // The first execution of the same machine code succeeds; the second
    // fails and must use the second invocation's original byte range.
    let input = "1 9223372036854775807 2";
    let baseline = cli(root, &["run", "main.tes", "--json"], input);
    let mut native = Command::new(root.join("kernel"));
    native.arg("--json");
    let native = run(&mut native, input);
    assert!(
        !baseline.status.success() && !native.status.success(),
        "{baseline:?} {native:?}"
    );
    let failure = |result: std::process::Output| -> serde_json::Value {
        serde_json::from_slice(&result.stderr).unwrap_or_else(|_| panic!("{result:?}"))
    };
    let baseline = failure(baseline);
    let native = failure(native);
    for field in ["class", "operation", "declaration", "call"] {
        assert_eq!(native[field], baseline[field], "{native}");
    }
    assert_eq!(native["operation"], "multiply", "{native}");
    assert_eq!(native["call"]["line"], 7, "{native}");
    assert_eq!(
        native["call"]["start"],
        source.lines().nth(6).unwrap().find("second(x)").unwrap(),
        "{native}"
    );
}

#[test]
fn callback_expansion_uses_static_callable_identity_and_reports_the_cycle() {
    let source = "main : Int → Int
apply(g, x) ← g(x)
increment(x) ← x + 1
nested(x) ← apply(increment, x)
main(x) ← apply(nested, x)";
    let program = Program::parse(source).unwrap();
    assert_eq!(program.run_scalars("7", false).unwrap().0, "⟨result: 8⟩");
    let recursive = "main : Int → Int
main(x) ← (g ↦ g(g))(g ↦ g(g))";
    let error = Program::parse(recursive).err().unwrap();
    assert!(
        error.contains("recursive expansion: main → lambda → lambda → lambda"),
        "{error}"
    );
    assert!(error.contains("call sites"), "{error}");
}

#[test]
fn expansion_budget_fails_at_the_same_call_on_repeated_attempts() {
    let mut source = String::from("main : Int → Int\nstep0(x) ← x + 1\n");
    for i in 1..=12 {
        use std::fmt::Write;
        let previous = i - 1;
        writeln!(source, "step{i}(x) ← step{previous}(step{previous}(x))").unwrap();
    }
    source.push_str("main(x) ← step12(x)\n");
    let rejected = || Program::parse(&source).err().unwrap();
    let first = rejected();
    assert!(
        first.contains("specialization exceeds 4096 expanded calls"),
        "{first}"
    );
    assert_eq!(first, rejected());
}

#[test]
fn distinct_static_shapes_exhaust_the_cpu_specialization_budget() {
    use std::fmt::Write;
    let source = |count| {
        let mut source = String::from(
            "main : Matrix F32 m n → Matrix F32 m n
twice(x) ← x + x
main(x) ←
",
        );
        for shape in 1..=count {
            writeln!(source, "  _ ← twice(x → reshape [{shape}])").unwrap();
        }
        source.push_str("  x\n");
        source
    };
    assert!(Program::parse(&source(512)).is_ok());
    let source = source(513);
    let rejected = || Program::parse_with_failure(&source).err().unwrap();
    let failure = rejected();
    assert_eq!(failure.operation.as_deref(), Some("specialization"));
    assert_eq!(failure.class, tessera::FailureClass::ResourceLimit);
    let counts = failure.counts.as_deref().unwrap();
    assert_eq!((counts.observed, counts.permitted), (513, 512));
    assert_eq!(failure.call.as_deref().unwrap().line, 516);
    assert_eq!(failure, rejected());
}

#[test]
fn nominal_helpers_ascribe_partial_actuals_and_nullary_results() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    let source = "type Choice ← Empty | Both(Int, Int)
make(a: Int, b: Int) → Choice ← b → Both(a)
empty() → Choice ← Empty
main(x: Int) → ⟨picked: Choice ∥ default: Choice⟩ ←
  withFirst ← make(7)
  ⟨picked: x → withFirst ∥ default: empty()⟩";
    fs::write(&path, source).unwrap();
    let output = cli(dir.path(), &["run", "main.tes"], "42");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "⟨picked: Both(7, 42), default: Empty()⟩"
    );

    fs::write(&path, source.replace("make(7)", "make(\"wrong\")")).unwrap();
    let output = cli(dir.path(), &["run", "main.tes"], "42");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("expected Int, got String"), "{stderr}");
}

#[test]
fn nullary_effects_run_only_when_explicitly_invoked() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(&entry, include_str!("fixtures/application/effects.tes")).unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    let program = linked.ordered_plan().unwrap().unwrap();
    let mut world = VirtualProvider::default();
    let grants = EffectGrants::default().stdout();
    let mut bindings = EffectBindings::new(&mut world, &grants, &grants, &grants);
    assert_eq!(
        program.run("", false, &mut bindings).unwrap().0,
        "⟨result: ()⟩"
    );
    assert_eq!(world.stdout(), "captured\nonce\n");
}

#[test]
fn partial_actuals_are_strict_and_direct_and_piped_order_differ() {
    let run = |body: &str| {
        Program::parse(&format!(
            "main : Int → Int\nfirst(a,b) ← a\nmain(x) ← {body}"
        ))
        .unwrap()
        .run_scalars("0", false)
        .unwrap_err()
        .declaration
        .unwrap()
        .line
    };
    assert_eq!(run("first(\n  quotient(1,x),\n  quotient(2,x))"), 4);
    assert_eq!(run("(quotient(2,x))\n  → first(quotient(1,x))"), 3);
    assert_eq!(run("\n  _ ← first(quotient(1,x))\n  42"), 4);
}

#[test]
fn rejects_extra_missing_and_ambiguous_actuals() {
    for (source, expected) in [
        (
            "f : Int → Int\npairUp(a,b) ← a + b\nf(x) ← pairUp(x, x, unknown)",
            "line 3, byte 23: pairUp: extra argument 3",
        ),
        (
            "f : Int → Int\npairUp(a,b) ← a + b\nf(x) ← pairUp(x)",
            "expects 2 arguments, got 1",
        ),
        (
            "f : Int → Int\nidentity(y) ← y\napply(g, x) ← g(x)\nf ← apply(identity, 1)",
            "this definition names no parameter, so its body has to be a function",
        ),
        (
            "f : Int → Int\nzero() ← 0\nf ← zero",
            "'zero' is a function; write 'zero()' to call it",
        ),
        (
            "f : Int → Int\nzero() ← 0\nf(x) ← x → zero",
            "extra argument 1",
        ),
    ] {
        let error = Program::parse(source).err().expect(source).to_string();
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn linked_extra_argument_points_to_the_original_byte() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    let body = "main(x: Int) → Int ← add(x, x, x)";
    fs::write(&entry, format!("add(a,b) ← a + b\n{body}\n")).unwrap();
    // The program fails before reading stdin; feeding a pipe races that failure.
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir.path())
        .args(["run", "main.tes"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let column = body.rfind('x').unwrap() + 1;
    assert!(
        stderr.contains(&format!("main.tes:line 2, byte {column}:")),
        "{stderr}"
    );
    assert!(stderr.contains("extra argument 3"), "{stderr}");
}

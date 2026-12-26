// structured conflict at tests/failure_order.rs
// base blob: f232efe69b144a5f4aa3d2bb751a333b207ff4da
// side epoch blob: 88a37b0e9838fc91821afdc2ea3007d93e7aa70f
// side large-ints blob: ccb501adcb3b64656c8551c7d27dbe321d2556ce

use std::{
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};
use tessera::{
    FailureClass,
    modules::{Capability, EffectBindings, EffectGrants, EffectProvider, Project, ProviderError},
};

#[derive(Default)]
struct Printer(Vec<String>);

impl EffectProvider for Printer {
    fn supports(&self, capability: Capability) -> bool {
        capability == Capability::Stdout
    }

    fn print(&mut self, text: &str) -> Result<(), ProviderError> {
        self.0.push(text.to_owned());
        Ok(())
    }
}

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[test]
fn strict_bindings_arguments_and_fields_keep_the_first_failure_and_committed_print() {
    let project = Project::load(fixture("first-failure-order.tes")).unwrap();
    let grants = EffectGrants::default().stdout();
    for name in ["bindings", "arguments", "pipeline", "fields"] {
        let linked = project.link_entry(Some(name), false).unwrap();
        let plan = linked.ordered_plan().unwrap().unwrap();
        assert!(plan.explain().contains("folded if to 42"), "{name}");
        for (input, operation, line) in [("9223372036854775807", "add", 3), ("1", "quotient", 4)] {
            let mut world = Printer::default();
            let mut reference = Printer::default();
            let failure = plan
                .run(
                    input,
                    false,
                    &mut EffectBindings::new(&mut world, &grants, &grants, &grants),
                )
                .unwrap_err();
            assert_eq!(
                failure,
                plan.reference(
                    input,
                    false,
                    &mut EffectBindings::new(&mut reference, &grants, &grants, &grants)
                )
                .unwrap_err(),
                "{name}"
            );
            assert_eq!(failure.class, FailureClass::Arithmetic, "{name}");
            assert_eq!(failure.operation.as_deref(), Some(operation), "{name}");
            assert_eq!(failure.declaration.unwrap().line, line, "{name}");
            assert_eq!(world.0, ["committed"], "{name}");
            assert_eq!(reference.0, world.0, "{name}");
        }
    }
}

#[test]
fn optimized_and_reference_keep_contract_clause_order() {
    let graph = tessera::parse(concat!(
        "requires input length ≥ 3\n",
        "requires input distinct\n",
        "ensures result nonnegative\n",
        "ensures result sum-of input\n",
        "f(xs) ← product xs\n",
    ))
    .unwrap();
    for (input, class, operation, line) in [
        (vec![1, 1], FailureClass::Precondition, "requires", 1),
        (
            vec![i64::MAX, 1, -1],
            FailureClass::Postcondition,
            "ensures",
            3,
        ),
    ] {
        let result = |inspect| {
            graph
                .run_with_failure(input.clone(), inspect, ToString::to_string)
                .err()
                .expect("contract must fail")
        };
        let failure = result(false);
        assert_eq!(failure, result(true));
        assert_eq!(failure.class, class);
        assert_eq!(failure.operation.as_deref(), Some(operation));
        assert_eq!(failure.declaration.unwrap().line, line);
    }
}

fn with_input(command: &mut Command, input: &str) -> Output {
    let mut child = command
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
}

fn failure_json(output: Output) -> serde_json::Value {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    serde_json::from_slice(&output.stderr).unwrap()
}

#[test]
fn arrays_report_the_first_logical_index_in_each_cpu_execution_mode() {
    let output_dir = tempfile::tempdir().unwrap();
    let cli = env!("CARGO_BIN_EXE_tessera");
    for (name, operation, input, reason) in [
        // Stored order overflows at index 3; transposed logical order
        // overflows at index 1 before the -1 can cancel.
        (
            "failure-index",
            "sum",
            format!("{} -1 1 2", i64::MAX),
            "sum overflow at logical index 1",
        ),
        // The fast loop encounters index 3 (column 1) before index 4
        // (column 0). The first logical output cell is column 0.
        (
            "axis-failure-index",
            "sumAxis",
            format!("{0} {0} 0 1 1 0", i64::MAX),
            "axis sum overflow at logical index 4",
        ),
        (
            "binary-failure-index",
            "add",
            format!("0 {0} 0 {0} 1 1", i64::MAX),
            "elementwise overflow or division by zero at logical index 2",
        ),
        (
            "unary-failure-index",
            "abs",
            format!("0 {} 0 {}", i64::MIN, i64::MIN),
            "abs overflow or invalid argument at logical index 2",
        ),
        (
            "exp-failure-index",
            "exp",
            "0 1000 1001".into(),
            "exp overflow or invalid argument at logical index 1",
        ),
    ] {
        let path = fixture(&format!("backends/{name}.tes"));
        let kernel = output_dir.path().join(name);
        let built = Command::new(cli)
            .args(["build", "--backend", "rust"])
            .arg(&path)
            .args(["--require-first-failure", "-o"])
            .arg(&kernel)
            .output()
            .unwrap();
        assert!(built.status.success(), "{built:?}");
        let run = |command| {
            failure_json(with_input(
                Command::new(cli).arg(command).arg(&path).arg("--json"),
                &input,
            ))
        };
        let planned = run("run");
        let reference = run("inspect");
        let native = failure_json(with_input(Command::new(kernel).arg("--json"), &input));
        for error in [&planned, &reference, &native] {
            assert_eq!(error["class"], "arithmetic", "{error}");
            assert_eq!(error["operation"], operation, "{error}");
            assert!(
                error["message"].as_str().unwrap().contains(reason),
                "{error}"
            );
            assert_eq!(error["declaration"], planned["declaration"]);
        }
        assert_eq!(planned, reference);
    }
}

#[test]
fn build_requires_an_ordered_backend_when_the_caller_needs_first_failure() {
    let work = tempfile::tempdir().unwrap();
    let dest = work.path().join("kernel");
    let path = fixture("backends/sum-f32.tes");
    for target in ["cuda", "cuda-tree", "cublas"] {
        let error = failure_json(
            Command::new(env!("CARGO_BIN_EXE_tessera"))
                .arg("build")
                .arg(&path)
                .args([
                    "--target",
                    target,
                    "--require-first-failure",
                    "--json",
                    "-o",
                ])
                .arg(&dest)
                .output()
                .unwrap(),
        );
        assert_eq!(error["class"], "unsupported_target", "{error}");
        assert_eq!(error["target"], target, "{error}");
        assert!(
            error["message"]
                .as_str()
                .unwrap()
                .contains("cannot guarantee the first checked failure")
        );
        assert!(!dest.exists());
    }
}

#[test]
fn stock_array_failures_keep_source_lines_across_helper_instances() {
    let work = tempfile::tempdir().unwrap();
    let cli = env!("CARGO_BIN_EXE_tessera");
    let twice = "twice(x) : Vec F32 n → Vec F32 n ← x × 2\n\n";
    let pair = "main(a,b) : Vec F32 n × Vec F32 n → Vec F32 n\n  ← ";
    let thrice = "thrice(x) : Vec F32 n → Vec F32 n ← x × 3\n\n";
    let single = "main(b) : Vec F32 n → Vec F32 n\n  ← ";
    let three = "three(x) : Vec F32 3 → Vec F32 3 ← x × 2\n\n";
    let n1: &[&str] = &["--dims", "n=1"];
    let n2: &[&str] = &["--dims", "n=2"];
    // Each case lists the plain stderr, which numbers the linked graph line.
    let overflow = "elementwise overflow or division by zero at logical index 0";
    for (index, (source, dims, inputs)) in [
        (
            format!("{twice}{single}twice b\n"),
            n1,
            vec![("3e38", format!("line 4: {overflow}"))],
        ),
        // The first failure is in the inner call, then in the outer one.
        (
            format!("{twice}{single}twice (twice b)\n"),
            n1,
            vec![
                ("3e38", format!("line 4: {overflow}")),
                ("1e38", format!("line 4: {overflow}")),
            ],
        ),
        (
            format!("{twice}{pair}twice a + twice b\n"),
            n1,
            vec![
                ("3e38 1", format!("line 4: {overflow}")),
                ("1 3e38", format!("line 4: {overflow}")),
            ],
        ),
        (
            format!("{twice}{thrice}{pair}twice (thrice a) + thrice (twice b)\n"),
            n1,
            vec![
                ("3e38 1", format!("line 5: {overflow}")),
                ("1 3e38", format!("line 7: {overflow}")),
            ],
        ),
        // Runtime shape guards, with one and two calls.
        (
            format!("{three}main(a) : Vec F32 n → Vec F32 3\n  ← three a\n"),
            n2,
            vec![("1 2", "line 6: x axis 0 expects 3: 3 conflicts with 2".into())],
        ),
        (
            format!("{three}main(a,b) : Vec F32 3 × Vec F32 n → Vec F32 3\n  ← three a + three b\n"),
            n2,
            vec![("1 2 3 1 2", "line 6: x axis 0 expects 3: 3 conflicts with 2".into())],
        ),
        // A specialized helper inside a row map, and a reverse-pass failure.
        (
            "f(x) : Vec I64 n → Vec I64 n ← x × 2\ng(x) : Vec I64 n → Vec I64 n ← f(f(x))\n\nmain(x) : Matrix I64 m n → Matrix I64 m n\n  ← x → mapRows(g)\n".into(),
            &["--dims", "m=1,n=2"],
            vec![(
                "1 9223372036854775807",
                "line 5: elementwise overflow or division by zero at logical index 1".into(),
            )],
        ),
        (
            "main(x) : Vec F64 n → Vec F64 n\n  ← grad(sum (x × 1e308 + x × 1e308), x)\n".into(),
            n1,
            vec![("0", "line 3: backward line 3 (%2): non-finite gradient".into())],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let path = work.path().join(format!("{index}.tes"));
        let kernel = work.path().join(format!("{index}"));
        std::fs::write(&path, &source).unwrap();
        let built = Command::new(cli)
            .args(["build", "--backend", "rust"])
            .arg(&path)
            .arg("-o")
            .arg(&kernel)
            .output()
            .unwrap();
        assert!(built.status.success(), "{source}{built:?}");
        for (input, plain) in inputs {
            let reference = failure_json(with_input(
                Command::new(cli)
                    .arg("run")
                    .arg(&path)
                    .args(["-", "--json"])
                    .args(dims),
                input,
            ));
            let native = failure_json(with_input(
                Command::new(&kernel).args(dims).arg("--json"),
                input,
            ));
            assert_eq!(native, reference, "{source}{input}");
            let text = with_input(Command::new(&kernel).args(dims), input);
            assert_eq!(
                String::from_utf8_lossy(&text.stderr),
                format!("{plain}\n"),
                "{source}{input}"
            );
        }
    }
}

/// Stock builds print the interpreter's JSON diagnostic for vector stages,
/// and keep their shorter plain text.
#[test]
fn stock_vector_failures_match_the_interpreter_exactly() {
    let cli = env!("CARGO_BIN_EXE_tessera");
    let dir = tempfile::tempdir().unwrap();
    let huge = "2147483648 2147483648";
    let min = "0 -9223372036854775808";
    let max = "1 9223372036854775807";
<<<<<<< epoch (current)
    let pairs = "spread(v) ← ∑i,j ((v[i] - v[j]) × v[i] + v[j])\nf(x) ← ⟨a: spread(x → abs) ∥ b: spread(x)⟩\n";
    let reals = "f(x) ←\n  y ← map(toF64, x) ÷ (x ÷ x)\n  sum ((((((y²)²)²)²)²) × y)\n";
    let nested = "f(x) ← ⟨a: ⟨d: ∑i,j (x[i] - x[j])²⟩⟩\n";
||||||| base
    let pairs = "spread(v) ← ∑i,j ((v[i] - v[j]) × v[i] + v[j])\nf(x) ← ⟨a: spread(x → abs) ∥ b: spread(x)⟩\n";
    let reals = "f(x) ←\n  y ← x ÷ (x ÷ x)\n  sum ((((((y²)²)²)²)²) × y)\n";
    let nested = "f(x) ← ⟨a: ⟨d: ∑i,j (x[i] - x[j])²⟩⟩\n";
=======
    let pairs = "spread(v) ← ∑i,j ((v[i] - v[j]) × v[i] + v[j])\nf(x) : Vec I64 n → ⟨a: I64 ∥ b: I64⟩ ← ⟨a: spread(x → abs) ∥ b: spread(x)⟩\n";
    let reals = "f(x) ←\n  y ← map(toF64, x) ÷ (x ÷ x)\n  sum ((((((y²)²)²)²)²) × y)\n";
    let nested = "f(x) : Vec I64 n → ⟨a: ⟨d: I64⟩⟩ ← ⟨a: ⟨d: ∑i,j (x[i] - x[j])²⟩⟩\n";
>>>>>>> large-ints (workspace changes)
    let rank = "pub main(x)\n  spec\n    requires length x ≥ 0\n  ← x → selectRank(1/2, lower)\n";
    let cases: &[(&str, &[(&str, &str, &str)])] = &[
        (
            pairs,
            &[
                (
                    min,
                    "absolute value overflow",
                    "absolute value overflow (from %0)",
                ),
                (
                    max,
                    "indexed sum overflow (i64)",
                    "integer overflow at %4 (i=1, j=0) (from %1)",
                ),
            ],
        ),
        (
            "f(x) : Vec I64 n → I64 ← ∑i x[i]\n",
            &[(
                max,
                "indexed sum overflow (i64)",
                "sum overflow at (i=1, j=0) (from %0)",
            )],
        ),
        (
            "f(x) : Vec I64 n → Vec I64 _ ← (x → lagDiff 1) + (x → reverse → windowSum 2)\n",
            &[
                (
                    "-2 9223372036854775807",
                    "lagDiff 1 overflow (i64)",
                    "lagDiff 1 overflow (i64) (from %0)",
                ),
                (
                    max,
                    "windowSum 2 overflow (i64)",
                    "windowSum 2 overflow (i64) (from %2)",
                ),
            ],
        ),
        (
            "f(x) : Vec I64 n → I64 ← x → scanSum → rowSum 2 → product\n",
            &[
                (
                    max,
                    "scanSum overflow (i64)",
                    "scanSum overflow (i64) (from %0)",
                ),
                (
                    "9223372036854775807 0",
                    "rowSum 2 overflow (i64)",
                    "rowSum 2 overflow (i64) (from %1)",
                ),
                (
                    "4294967296 0 0 0",
                    "product overflow (i64)",
                    "product overflow (i64) (from %2)",
                ),
            ],
        ),
        (
            reals,
            &[(
                huge,
                "non-finite result",
                "line 3: non-finite F64 result (from %9)",
            )],
        ),
        (
            nested,
            &[
                (
                    "1 -9223372036854775808",
                    "indexed sum overflow (i64)",
                    "distance difference overflow (from %0)",
                ),
                (
                    max,
                    "indexed sum overflow (i64)",
                    "distance energy overflow (from %0)",
                ),
            ],
        ),
        (
            rank,
            &[(
                "",
                "rank selection requires nonempty input",
                "rank selection requires nonempty input (from %0)",
            )],
        ),
    ];
    for (index, (source, inputs)) in cases.iter().enumerate() {
        let path = dir.path().join(format!("case{index}.tes"));
        let binary = dir.path().join(format!("case{index}"));
        std::fs::write(&path, source).unwrap();
        let built = Command::new(cli)
            .args(["build", "--backend", "rust"])
            .arg(&path)
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();
        assert!(built.status.success(), "{built:?}");
        for (input, plain, located) in *inputs {
            let reference = failure_json(with_input(
                Command::new(cli)
                    .arg("run")
                    .arg(&path)
                    .args(["-", "--json"]),
                input,
            ));
            let message = reference["message"].as_str().unwrap();
            assert!(message.ends_with(located), "{source}: {message}");
            let stock = failure_json(with_input(Command::new(&binary).arg("--json"), input));
            assert_eq!(stock, reference, "{source}");
            let stderr = with_input(&mut Command::new(&binary), input).stderr;
            assert_eq!(String::from_utf8(stderr).unwrap(), format!("{plain}\n"));
        }
    }
}

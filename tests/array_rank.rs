#[path = "support/builds.rs"]
mod builds;

use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
use tessera::{FailureClass, composite::Program};

fn cli(args: &[&str], input: &str) -> Output {
    execute(
        Command::new(env!("CARGO_BIN_EXE_tessera")).args(args),
        input,
    )
}

fn execute(command: &mut Command, input: &str) -> Output {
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

fn stdout(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn build(backend: &str, source: &Path, dir: &Path) -> PathBuf {
    let kernel = dir.join("program");
    stdout(cli(
        &[
            "build",
            "--backend",
            backend,
            source.to_str().unwrap(),
            "-o",
            kernel.to_str().unwrap(),
        ],
        "",
    ));
    kernel
}

fn assert_failure_parity(a: &serde_json::Value, b: &serde_json::Value, detail: &str) {
    for field in ["class", "operation", "declaration", "call", "related"] {
        assert_eq!(a[field], b[field], "{field}");
    }
    for failure in [a, b] {
        assert!(
            failure["message"].as_str().unwrap().contains(detail),
            "{failure}"
        );
    }
}

#[test]
fn annotated_scalar_calls_are_whole_value_and_explicit_map_runs() {
    for backend in builds::backends() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("scalar.tes");
        let source = "inc(x: I64) → I64 ← x + 1
pub main(x: Vec I64 n) → Vec I64 n ← map(inc,x)";
        std::fs::write(&path, source.replace("map(inc,x)", "inc(x)")).unwrap();
        let error = cli(&["type", path.to_str().unwrap()], "");
        assert!(!error.status.success());
        let error = String::from_utf8(error.stderr).unwrap();
        assert!(error.contains("expects I64, got Vec I64 n"), "{error}");

        std::fs::write(&path, source).unwrap();
        let path_str = path.to_str().unwrap();
        let kernel = build(backend, &path, dir.path());
        let inspect = stdout(cli(&["inspect", path_str], "2 4 -1"));
        assert!(inspect.contains("I64[3] = [3, 5, 0]"), "{inspect}");
        assert_eq!(
            stdout(cli(&["run", path_str], "2 4 -1")).trim(),
            "⟨result: [3, 5, 0]⟩"
        );
        assert_eq!(
            stdout(execute(&mut Command::new(&kernel), "2 4 -1")).trim(),
            "⟨result: [3, 5, 0]⟩"
        );
        assert_eq!(
            stdout(execute(&mut Command::new(&kernel), "")).trim(),
            "⟨result: []⟩"
        );
        let failure = |output: Output| {
            assert!(!output.status.success());
            serde_json::from_slice::<serde_json::Value>(&output.stderr).unwrap()
        };
        let input = i64::MAX.to_string();
        let interpreted = failure(cli(&["run", path_str, "--json"], &input));
        let generated = failure(execute(Command::new(&kernel).arg("--json"), &input));
        assert_eq!(interpreted["class"], "arithmetic");
        assert_eq!(interpreted["operation"], "add");
        assert_failure_parity(&interpreted, &generated, "elementwise overflow");
    }
}

#[test]
fn map_rows_runs_imported_mean_and_does_not_call_it_on_zero_rows() {
    for backend in builds::backends() {
        let source = Path::new("tests/fixtures/array-helpers/rank-map.tes");
        let path = source.to_str().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let kernel = build(backend, source, dir.path());
        let run = |dims, input| stdout(cli(&["run", path, "--dims", dims], input));
        let native =
            |dims, input| stdout(execute(Command::new(&kernel).args(["--dims", dims]), input));
        assert_eq!(run("m=2,n=3", "1 2 3 4 5 6").trim(), "⟨result: [2, 5]⟩");
        assert_eq!(
            native("m=2,n=3", "1 2 3 4 5 6"),
            run("m=2,n=3", "1 2 3 4 5 6")
        );
        assert_eq!(native("m=0,n=0", ""), run("m=0,n=0", ""));
        assert_eq!(run("m=0,n=0", "").trim(), "⟨result: []⟩");
        for error in [
            cli(&["run", path, "--dims", "m=2,n=0", "--json"], ""),
            execute(
                Command::new(&kernel).args(["--dims", "m=2,n=0", "--json"]),
                "",
            ),
        ] {
            assert!(!error.status.success());
            let failure: serde_json::Value = serde_json::from_slice(&error.stderr).unwrap();
            assert_eq!(failure["operation"], "divide");
        }

        let bad = dir.path().join("bad.tes");
        let text = std::fs::read_to_string(source)
            .unwrap()
            .replace("Vec F64 m", "F64")
            .replace("x → mapRows(mean)", "mean(x)");
        std::fs::write(&bad, text).unwrap();
        let error = cli(&["type", bad.to_str().unwrap()], "");
        assert!(!error.status.success());
        let error = String::from_utf8_lossy(&error.stderr);
        assert!(
            error.contains("std.stats needs a Vec or Seq of numbers, got a matrix with axes m × n"),
            "{error}"
        );
    }
}

#[test]
fn map_rows_stacks_strided_rows_and_preserves_empty_result_axes() {
    let program = Program::parse(
        "f : Matrix Int m 3 → Matrix Int 3 m\n\
         square(x) ← x²\n\
         f(x) ← mapRows(square,x → transpose)",
    )
    .unwrap();
    assert_eq!(
        program.run_dims(&[1, 2, 3, 4, 5, 6], "").unwrap(),
        "⟨result: [[1, 16], [4, 25], [9, 36]]⟩"
    );
    let program = Program::parse(
        "f : Matrix F64 m n → Matrix F64 m n\n\
         identity : Vec F64 width → Vec F64 width\n\
         identity(x) ← x\n\
         f(x) ← mapRows(identity,x)",
    )
    .unwrap();
    assert!(
        program
            .inspect_real(&[], "m=0,n=3")
            .unwrap()
            .contains("F64[0, 3] = []")
    );
}

#[test]
fn partial_map_callbacks_keep_shape_checks_inside_the_loop() {
    for backend in builds::backends() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("partial.tes");
        std::fs::write(
            &path,
            "row(c: Vec F64 2,x: Vec F64 n) → Vec F64 n ← x
pub main(x: Matrix F64 m 3,y: Vec F64 k) → ⟨seen: Matrix F64 m 3 ∥ keep: Vec F64 k⟩ ←
  seen ← x → mapRows(row(y))
  ⟨seen: seen ∥ keep: y⟩",
        )
        .unwrap();
        let path_str = path.to_str().unwrap();
        let kernel = build(backend, &path, dir.path());
        let run = |dims, input| cli(&["run", path_str, "--json", "--dims", dims], input);
        let native = |dims, input| {
            execute(
                Command::new(&kernel).args(["--json", "--dims", dims]),
                input,
            )
        };
        for output in [run("m=0,k=1", "8"), native("m=0,k=1", "8")] {
            assert!(stdout(output).contains("⟨seen: [], keep: [8]⟩"));
        }
        let failure = |output: Output| {
            assert!(!output.status.success());
            serde_json::from_slice::<serde_json::Value>(&output.stderr).unwrap()
        };
        let interpreted = failure(run("m=1,k=1", "1 2 3 8"));
        let generated = failure(native("m=1,k=1", "1 2 3 8"));
        assert_eq!(interpreted["operation"], "array_call_shape");
        assert_failure_parity(&interpreted, &generated, "2 conflicts with 1");
    }
}

#[test]
fn map_rows_of_an_offset_strided_view_matches_generated_cpu_and_checks_shapes() {
    for backend in builds::backends() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("views.tes");
        std::fs::write(
            &path,
            "offset(c: Vec Int 2,x: Vec Int n) → Vec Int 2 ← x + c
pub main(x: Matrix Int m 4,y: Vec Int k) → Matrix Int 2 2 ←
  view ← x → sliceAxis(1, 1, 3) → transpose
  view → mapRows(offset(y))",
        )
        .unwrap();
        let path_str = path.to_str().unwrap();
        let kernel = build(backend, &path, dir.path());
        let run = |dims, input| cli(&["run", path_str, "--json", "--dims", dims], input);
        let native = |dims, input| {
            execute(
                Command::new(&kernel).args(["--json", "--dims", dims]),
                input,
            )
        };
        for (dims, input, expected) in [
            (
                "m=2,k=2",
                "1 2 3 4 5 6 7 8 10 20",
                "⟨result: [[12, 26], [13, 27]]⟩",
            ),
            ("m=1,k=2", "1 2 3 4 10 20", "⟨result: [[12, 22], [13, 23]]⟩"),
        ] {
            assert_eq!(stdout(run(dims, input)).trim(), expected);
            assert_eq!(stdout(native(dims, input)).trim(), expected);
            assert!(stdout(cli(&["inspect", path_str, "--dims", dims], input)).contains(expected));
        }
        for (dims, input, operation, detail) in [
            (
                "m=2,k=1",
                "1 2 3 4 5 6 7 8 10",
                "array_call_shape",
                "2 conflicts with 1",
            ),
            (
                "m=3,k=2",
                "1 2 3 4 5 6 7 8 9 10 11 12 10 20",
                "add",
                "broadcast mismatch",
            ),
        ] {
            let failure = |output: Output| {
                assert!(!output.status.success());
                serde_json::from_slice::<serde_json::Value>(&output.stderr).unwrap()
            };
            let interpreted = failure(run(dims, input));
            let generated = failure(native(dims, input));
            assert_eq!(interpreted["class"], "bounds");
            assert_eq!(interpreted["operation"], operation);
            assert_failure_parity(&interpreted, &generated, detail);
        }

        let program = Program::parse(
        "f : Matrix Int 2 4 → ⟨view: Matrix Int 2 2 ∥ empty: Matrix Int 2 0 ∥ mapped: Vec Int 2⟩
f(x) ←
  view ← x → sliceAxis 1 1 3 → transpose
  ⟨view: view ∥ empty: view → sliceAxis 1 1 1 ∥ mapped: mapRows(sum,view)⟩",
    )
    .unwrap();
        let output = program
            .run_array_json(&serde_json::json!([1, 2, 3, 4, 5, 6, 7, 8]), "", true)
            .unwrap();
        assert_eq!(
            output["fields"],
            serde_json::json!([
                ["view", [[2, 6], [3, 7]]],
                ["empty", []],
                ["mapped", [8, 10]],
            ])
        );
    }
}

#[test]
fn lambda_maps_keep_symbolic_reshape_checks_and_empty_axes() {
    for backend in builds::backends() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("product.tes");
        std::fs::write(
            &path,
            "guard(w: Vec Int 2,x: Vec Int n) → Vec Int n ← x
pub main(x: Matrix Int m b*c,w: Vec Int k) → Array Int [m,b,c] ←
  repack ← row ↦ guard(w,row) → reshape([b,_]) → flatten
  split ← row ↦ row → reshape([b,_])
  x → mapRows(repack) → mapRows(split)",
        )
        .unwrap();
        let path_str = path.to_str().unwrap();
        let kernel = build(backend, &path, dir.path());
        let plan = stdout(cli(&["plan", path_str], ""));
        assert!(plan.contains("reshape axis 1 = c; guard: b ≠ 0"), "{plan}");
        let run = |dims, input| cli(&["run", path_str, "--json", "--dims", dims], input);
        let native = |dims, input| {
            execute(
                Command::new(&kernel).args(["--json", "--dims", dims]),
                input,
            )
        };
        for (dims, input, expected) in [
            (
                "m=1,b=2,c=2,k=2",
                "1 2 3 4 7 8",
                "⟨result: [[[1, 2], [3, 4]]]⟩",
            ),
            ("m=0,b=0,c=2,k=1", "7", "⟨result: []⟩"),
        ] {
            assert_eq!(stdout(run(dims, input)).trim(), expected);
            assert_eq!(stdout(native(dims, input)).trim(), expected);
        }
        let trace = stdout(cli(
            &["inspect", path_str, "--dims", "m=0,b=0,c=2,k=1"],
            "7",
        ));
        assert!(trace.contains("Int[0, 0, 2] = []"), "{trace}");
        for (dims, input, operation, detail) in [
            (
                "m=1,b=2,c=2,k=1",
                "1 2 3 4 7",
                "array_call_shape",
                "2 conflicts with 1",
            ),
            ("m=1,b=0,c=2,k=2", "7 8", "reshape", "zero divisor"),
        ] {
            let failure = |output: Output| {
                assert!(!output.status.success());
                serde_json::from_slice::<serde_json::Value>(&output.stderr).unwrap()
            };
            let interpreted = failure(run(dims, input));
            let generated = failure(native(dims, input));
            assert_eq!(interpreted["class"], "bounds");
            assert_eq!(interpreted["operation"], operation);
            assert_failure_parity(&interpreted, &generated, detail);
        }
    }
}

#[test]
fn broadcasting_uses_runtime_singletons_and_reports_incompatible_axes() {
    for backend in builds::backends() {
        let source = Path::new("tests/fixtures/array-helpers/rank-broadcast.tes");
        let path = source.to_str().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let kernel = build(backend, source, dir.path());
        let plan = stdout(cli(&["type", path], ""));
        assert!(
            plan.contains("broadcast(p,q)") && plan.contains("one is 1"),
            "{plan}"
        );
        let interface = stdout(cli(&["exports", path, "--expanded"], ""));
        assert!(
            interface.contains("must be equal or one must be 1"),
            "{interface}"
        );
        for (dims, input, expected) in [
            (
                "m=2,p=1,q=3",
                "10 20 1 2 3",
                "⟨result: [[11, 12, 13], [21, 22, 23]]⟩",
            ),
            (
                "m=2,p=3,q=1",
                "1 2 3 4 5 6 10",
                "⟨result: [[11, 12, 13], [14, 15, 16]]⟩",
            ),
            ("m=1,p=2,q=2", "10 20 1 2", "⟨result: [[11, 22]]⟩"),
        ] {
            assert_eq!(
                stdout(cli(&["run", path, "--dims", dims], input)).trim(),
                expected
            );
            assert_eq!(
                stdout(execute(Command::new(&kernel).args(["--dims", dims]), input)).trim(),
                expected
            );
        }
        let bad = ["--dims", "m=2,p=2,q=3", "--json"];
        let interpreted = cli(&["run", path, bad[0], bad[1], bad[2]], "1 2 3 4 5 6 7");
        let generated = execute(Command::new(&kernel).args(bad), "1 2 3 4 5 6 7");
        assert!(!interpreted.status.success() && !generated.status.success());
        let a: serde_json::Value = serde_json::from_slice(&interpreted.stderr).unwrap();
        let b: serde_json::Value = serde_json::from_slice(&generated.stderr).unwrap();
        assert_eq!(a["class"], "bounds");
        assert_eq!(a["operation"], "add");
        assert_failure_parity(&a, &b, "broadcast mismatch at trailing axis 1");
    }
}

#[test]
fn zero_broadcast_and_whole_value_rank_checks() {
    let program =
        Program::parse("f : Matrix F64 0 3 × Matrix F64 1 3 → Matrix F64 0 3\nf(x,y) ← x+y")
            .unwrap();
    let outputs = program.real_outputs(&[1., 2., 3.], "").unwrap();
    assert_eq!(outputs[0].shape, [0, 3]);
    assert!(outputs[0].values.is_empty());
    let program =
        Program::parse("f : Matrix Int p 3 × Matrix Int 1 3 → Matrix Int p 3\nf(x,y) ← x+y")
            .unwrap();
    assert_eq!(program.run_dims(&[1, 2, 3], "").unwrap(), "⟨result: []⟩");
    for (source, expected) in [
        (
            "f : Array F64 [2,3,1,1] × Array F64 [3,2,1,1] → Array F64 [2,3,1,1]\nf(x,y) ← x@y",
            "equal batch and inner dimensions",
        ),
        (
            "f : Matrix Int 2 2 → Vec Int 2\nf(x) ← map(abs,x)",
            "map requires a vector",
        ),
        (
            "f : Vec F64 3 → Vec F64 3\nf(x) ← mapRows(sum,x)",
            "mapRows requires a matrix",
        ),
    ] {
        let failure = Program::parse_with_failure(source).err().unwrap();
        assert_eq!(failure.class, FailureClass::Diagnostic);
        assert!(failure.message.contains(expected), "{failure}");
    }
}

#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

#[path = "../examples/native-runtime-distribution.rs"]
#[allow(dead_code)]
mod distribution;

use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const TESSERA: &str = env!("CARGO_BIN_EXE_tessera");
const FIXTURES: &str = include_str!("fixtures/native_conformance.json");

fn output(mut command: Command, input: &[u8]) -> Output {
    let mut child = command
        .env("CUDA_VISIBLE_DEVICES", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Err(error) = child.stdin.take().unwrap().write_all(input) {
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    }
    child.wait_with_output().unwrap()
}

fn success(output: &Output, label: &str) {
    assert!(
        output.status.success(),
        "{label}: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn version(tool: &str, args: &[&str]) -> String {
    let output = Command::new(tool).args(args).output().unwrap_or_else(|e| {
        panic!("{tool} required for both-emitter conformance: {e}");
    });
    success(&output, tool);
    String::from_utf8(output.stdout).unwrap()
}

fn invoke(program: &Path, prefix: &[&str], case: &Value, json: bool) -> Output {
    let mut command = Command::new(program);
    let args = case["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|arg| arg.as_str().unwrap());
    command.args(prefix).args(args);
    if json {
        command.arg("--json");
    }
    let bytes;
    let input = if let Some(text) = case["input"].as_str() {
        text.as_bytes()
    } else {
        bytes = case["input_bytes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|byte| u8::try_from(byte.as_u64().unwrap()).unwrap())
            .collect::<Vec<_>>();
        &bytes
    };
    output(command, input)
}

fn compare(reference: &Output, actual: &Output, label: &str) -> Option<String> {
    let same_stderr = if !reference.status.success() && !actual.status.success() {
        let a: Option<serde_json::Value> = serde_json::from_slice(&reference.stderr).ok();
        let b: Option<serde_json::Value> = serde_json::from_slice(&actual.stderr).ok();
        a.is_some() && a == b
    } else {
        reference.stderr == actual.stderr
    };
    if reference.status.code() == actual.status.code()
        && reference.stdout == actual.stdout
        && same_stderr
    {
        None
    } else {
        Some(format!(
            "{label}: reference ({:?}, {:?}, {}) target ({:?}, {:?}, {})",
            reference.status.code(),
            String::from_utf8_lossy(&reference.stdout),
            String::from_utf8_lossy(&reference.stderr),
            actual.status.code(),
            String::from_utf8_lossy(&actual.stdout),
            String::from_utf8_lossy(&actual.stderr)
        ))
    }
}

/// The stock backend and the packaged ones.
fn backends() -> Vec<&'static str> {
    ["rust"]
        .into_iter()
        .chain(distribution::llvm_helper::backends())
        .collect()
}

fn build(source: &Path, output_path: &Path, backend: &str, runtime: &Path, requirement: &Path) {
    let mut command = Command::new(TESSERA);
    command.arg("build").arg(source).arg("-o").arg(output_path);
    if backend != "rust" {
        command
            .args(["--backend", backend, "--runtime-dir"])
            .arg(runtime)
            .arg("--runtime-requirement")
            .arg(requirement);
    }
    success(
        &output(command, b""),
        &format!("build {backend}: {}", source.display()),
    );
}

const SEED: u64 = 734;

#[test]
fn ordered_axis_fixture_matches_stock_and_packaged_backends() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let runtime = root.join("runtime");
    fs::create_dir(&runtime).unwrap();
    let core = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/package_core_v1.c");
    let requirement = root.join("requirement.json");
    fs::write(
        &requirement,
        distribution::build_shared(&runtime, &core, "cc").unwrap(),
    )
    .unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/backends/axis-failure-index.tes");
    let executables: Vec<_> = backends()
        .iter()
        .map(|backend| {
            let exe = root.join(backend);
            build(&source, &exe, backend, &runtime, &requirement);
            exe
        })
        .collect();
    for (input, expected_index) in [
        ("9223372036854775807 9223372036854775807 0 1 1 0", Some(4)),
        ("9223372036854775807 0 0 0 0 0", None),
        ("1 2 3 4 5 6", None),
    ] {
        let case = json!({"args": [], "input": input});
        let reference = invoke(
            Path::new(TESSERA),
            &["run", source.to_str().unwrap()],
            &case,
            true,
        );
        if let Some(index) = expected_index {
            let diagnostic: Value = serde_json::from_slice(&reference.stderr).unwrap();
            assert!(
                diagnostic["message"]
                    .as_str()
                    .unwrap()
                    .contains(&format!("logical index {index}"))
            );
            assert_eq!(diagnostic["operation"], "sumAxis");
        } else {
            success(&reference, "interpreter");
        }
        for exe in &executables {
            let actual = invoke(exe, &[], &case, true);
            assert!(
                compare(&reference, &actual, &exe.display().to_string()).is_none(),
                "{actual:?}"
            );
        }
    }
    let transposed = root.join("axis-transposed.tes");
    fs::write(
        &transposed,
        "main(x) : Matrix Int 2 2 → Vec Int 2 ← x → transpose → sumAxis 1\n",
    )
    .unwrap();
    let case = json!({"args": [], "input": "9223372036854775807 0 1 0"});
    let reference = invoke(
        Path::new(TESSERA),
        &["run", transposed.to_str().unwrap()],
        &case,
        true,
    );
    let diagnostic: Value = serde_json::from_slice(&reference.stderr).unwrap();
    assert!(
        diagnostic["message"]
            .as_str()
            .unwrap()
            .contains("logical index 1")
    );
    for backend in backends() {
        let exe = root.join(format!("transposed-{backend}"));
        build(&transposed, &exe, backend, &runtime, &requirement);
        let actual = invoke(&exe, &[], &case, true);
        assert!(
            compare(&reference, &actual, backend).is_none(),
            "{actual:?}"
        );
    }
}

/// Imported `exp` symbols with their glibc version, as listed by `nm -D`.
fn exp_imports(binary: &Path) -> Vec<String> {
    let output = Command::new("nm").arg("-D").arg(binary).output().unwrap();
    success(&output, "nm -D");
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| line.split_whitespace().last())
        .filter(|symbol| symbol.split('@').next() == Some("exp"))
        .map(str::to_owned)
        .collect()
}

fn inventory_libraries(output: &Output) -> Vec<String> {
    let inventory: Value = serde_json::from_slice(&output.stdout).unwrap();
    inventory["system_libraries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|library| library.as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn checked_exp_matches_interpreter_bits_and_first_failure() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let runtime = root.join("runtime");
    fs::create_dir(&runtime).unwrap();
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let core = manifest.join("runtime/native_cpu/package_core_v1.c");
    let requirement = root.join("requirement.json");
    fs::write(
        &requirement,
        distribution::build_shared(&runtime, &core, "cc").unwrap(),
    )
    .unwrap();
    let program = |name: &str, text: &str| {
        let path = root.join(format!("{name}.tes"));
        fs::write(&path, text).unwrap();
        path
    };
    let packaged = |source: &Path, name: &str| {
        let build = |backend| {
            let exe = root.join(format!("{name}-{backend}"));
            build(source, &exe, backend, &runtime, &requirement);
            exe
        };
        backends().into_iter().map(build).collect::<Vec<_>>()
    };
    let agree = |source: &Path, executables: &[PathBuf], case: &Value| {
        let reference = invoke(
            Path::new(TESSERA),
            &["run", source.to_str().unwrap()],
            case,
            true,
        );
        for exe in executables {
            let actual = invoke(exe, &[], case, true);
            if let Some(difference) = compare(&reference, &actual, &exe.display().to_string()) {
                panic!("{difference}");
            }
        }
        reference
    };

    // Strict Real precision: every packaged result must have the bits of the
    // reference `f64::exp`, including the overflow and subnormal edges.
    let sweep = program("sweep", "main(xs) : Vec Real n → Vec Real n ← exp xs\n");
    let sweep_exes = packaged(&sweep, "sweep");
    let mut state = SEED;
    let mut inputs = vec![
        0.0,
        -0.0,
        1.0,
        -1.0,
        1e-300,
        -1e-300,
        5e-324,
        0.5,
        std::f64::consts::LN_2,
        std::f64::consts::LN_10,
        709.782712893384,
        -708.3964185322641,
        -745.1332191019411,
        -745.1332191019412,
        -746.0,
        -1e300,
    ];
    for _ in 0..4000 {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let unit = (state >> 11) as f64 / (1u64 << 53) as f64;
        inputs.push(match state % 4 {
            0 => unit * 1456.0 - 746.0,
            1 => unit * 40.0 - 20.0,
            2 => (unit - 0.5) * 1e-6,
            _ => 709.0 + unit * 0.782712893384,
        });
    }
    let text = inputs
        .iter()
        .map(|x| format!("{x:?}"))
        .collect::<Vec<_>>()
        .join(" ");
    let case = json!({"args": ["--dims", format!("n={}", inputs.len())], "input": text});
    let reference = agree(&sweep, &sweep_exes, &case);
    success(&reference, "interpreter sweep");
    let rendered = String::from_utf8(reference.stdout).unwrap();
    let values = rendered
        .trim()
        .strip_prefix("⟨result: [")
        .and_then(|rest| rest.strip_suffix("]⟩"))
        .unwrap();
    let values: Vec<f64> = values.split(", ").map(|x| x.parse().unwrap()).collect();
    assert_eq!(values.len(), inputs.len());
    for (x, y) in inputs.iter().zip(&values) {
        assert_eq!(y.to_bits(), x.exp().to_bits(), "exp({x:?})");
    }
    // The native artifacts bind the same versioned C library function as the
    // interpreter; programs without `exp` keep their existing dependencies.
    let reference_imports = exp_imports(Path::new(TESSERA));
    assert_eq!(reference_imports.len(), 1, "{reference_imports:?}");
    for exe in &sweep_exes {
        assert_eq!(exp_imports(exe), reference_imports, "{}", exe.display());
    }

    // First failure, by logical index, for the coverage fixture.
    let fixture = manifest.join("tests/fixtures/backends/exp-failure-index.tes");
    let fixture_exes = packaged(&fixture, "fixture");
    for (input, index) in [
        ("0 1000 1001", Some(1)),
        ("1001 0 0", Some(0)),
        ("0 -1 709.79", Some(2)),
        ("709.782712893384 -745.1332191019411 -746", None),
    ] {
        let reference = agree(
            &fixture,
            &fixture_exes,
            &json!({"args": [], "input": input}),
        );
        match index {
            Some(index) => {
                let diagnostic: Value = serde_json::from_slice(&reference.stderr).unwrap();
                assert_eq!(diagnostic["class"], "arithmetic");
                assert_eq!(diagnostic["operation"], "exp");
                assert!(
                    diagnostic["message"]
                        .as_str()
                        .unwrap()
                        .ends_with(&format!("at logical index {index}")),
                    "{diagnostic}"
                );
            }
            None => success(&reference, input),
        }
    }

    // Logical rather than physical order after an authored transpose, a
    // scalar exp after a reduction, and an earlier exp failure before a later
    // sum failure.
    for (name, text, inputs) in [
        (
            "transposed",
            "main(x) : Matrix Real 2 2 → Matrix Real 2 2 ← x → transpose → exp\n",
            &["0 1000 0 0", "1000 0 0 1000", "1 2 3 4"][..],
        ),
        (
            "reduced",
            "main(xs) : Vec Real 3 → Real ← xs → sum → exp\n",
            &["300 300 109.78", "300 300 300", "1 2 3"][..],
        ),
        (
            "then-sum",
            "main(xs) : Vec Real 3 → Real ← xs → exp → sum\n",
            &["1 1000 709.7", "709.7 709.7 1000", "0 1 2"][..],
        ),
    ] {
        let source = program(name, text);
        let executables = packaged(&source, name);
        for input in inputs {
            agree(&source, &executables, &json!({"args": [], "input": input}));
        }
    }

    // Dependency inventory names libm for exp only.
    let inventory = |source: &Path, name: &str, backend: &str| {
        let mut command = Command::new(TESSERA);
        command
            .arg("build")
            .arg(source)
            .args(["--backend", backend, "--runtime-dir"])
            .arg(&runtime)
            .arg("--runtime-requirement")
            .arg(&requirement)
            .arg("--dependency-inventory")
            .arg("-o")
            .arg(root.join(format!("inventory-{name}-{backend}")));
        let result = output(command, b"");
        success(&result, backend);
        inventory_libraries(&result)
    };
    let plain = manifest.join("tests/fixtures/backends/sum-int.tes");
    for backend in distribution::llvm_helper::backends() {
        assert!(inventory(&fixture, "exp", backend).contains(&"libm.so.6".to_owned()));
        assert!(!inventory(&plain, "sum", backend).contains(&"libm.so.6".to_owned()));
    }

    // Negative controls: sibling checked unary operations remain outside the
    // packaged subset and refuse before publishing an executable or dump.
    for op in ["sqrt", "sign"] {
        let source = program(
            op,
            &format!("main(xs) : Vec Real 3 → Vec Real 3 ← {op} xs\n"),
        );
        for backend in distribution::llvm_helper::backends() {
            let exe = root.join(format!("{op}-{backend}"));
            let dump = root.join(format!("{op}-{backend}.ssa"));
            let mut command = Command::new(TESSERA);
            command
                .arg("build")
                .arg(&source)
                .args(["--backend", backend, "--runtime-dir"])
                .arg(&runtime)
                .arg("--runtime-requirement")
                .arg(&requirement)
                .arg("--dump-ssa")
                .arg(&dump)
                .arg("--json")
                .arg("-o")
                .arg(&exe);
            let result = output(command, b"");
            assert!(!result.status.success(), "{op} {backend}");
            let diagnostic: Value = serde_json::from_slice(&result.stderr).unwrap();
            assert_eq!(diagnostic["class"], "unsupported_target", "{diagnostic}");
            assert_eq!(diagnostic["operation"], op, "{diagnostic}");
            assert!(!exe.exists() && !dump.exists(), "{op} {backend} published");
        }
    }
}

#[test]
fn named_records_publish_exp_and_take_fields_only_after_success() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let runtime = root.join("runtime");
    fs::create_dir(&runtime).unwrap();
    let core = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/package_core_v1.c");
    let requirement = root.join("requirement.json");
    fs::write(
        &requirement,
        distribution::build_shared(&runtime, &core, "cc").unwrap(),
    )
    .unwrap();
    // Each case gives stdout, or the operation and message suffix of the
    // failure. Earlier fields have already been computed in every failure.
    type Expected<'a> = Result<&'a str, (&'a str, &'a str)>;
    let programs: &[(&str, &str, &[(&str, Expected<'_>)])] = &[
        (
            "exp-fields",
            "main(xs) : Vec Real n → ⟨total: Real ∥ grown: Vec Real n ∥ peak: Real⟩ ←
  total ← sum xs
  grown ← exp xs
  ⟨total: total ∥ grown: grown ∥ peak: exp total⟩
",
            &[
                (
                    "0 1 -1",
                    Ok("⟨total: 0, grown: [1, 2.718281828459045, 0.36787944117144233], peak: 1⟩\n"),
                ),
                ("", Ok("⟨total: 0, grown: [], peak: 1⟩\n")),
                (
                    "1 1000 2",
                    Err((
                        "exp",
                        "line 3: exp overflow or invalid argument at logical index 1",
                    )),
                ),
                (
                    "400 400",
                    Err((
                        "exp",
                        "line 4: exp overflow or invalid argument at logical index 0",
                    )),
                ),
            ],
        ),
        (
            // `take` belongs to the integer vector profile, which has no exp.
            "take-fields",
            "main(xs) ←
  head ← xs → take 2
  ⟨size: length xs ∥ head: head ∥ total: sum xs⟩
",
            &[
                ("1 2 3", Ok("⟨size: 3, head: [1, 2], total: 6⟩\n")),
                (
                    "1",
                    Err(("take", "take 2 requires length ≥ 2, got 1 (from %0)")),
                ),
                (
                    "9223372036854775807 1 0",
                    Err(("sum", "sum overflow (i64) (from %0)")),
                ),
            ],
        ),
    ];
    for (name, text, cases) in programs {
        let source = root.join(format!("{name}.tes"));
        fs::write(&source, text).unwrap();
        for backend in backends() {
            let executable = root.join(format!("{name}-{backend}"));
            build(&source, &executable, backend, &runtime, &requirement);
            for (input, expected) in *cases {
                let case = json!({"args": [], "input": input});
                let reference = invoke(
                    Path::new(TESSERA),
                    &["run", source.to_str().unwrap()],
                    &case,
                    true,
                );
                let actual = invoke(&executable, &[], &case, true);
                let label = format!("{backend} {name} {input:?}");
                if let Some(difference) = compare(&reference, &actual, &label) {
                    panic!("{difference}");
                }
                match expected {
                    Ok(stdout) => {
                        success(&actual, &label);
                        assert_eq!(String::from_utf8_lossy(&actual.stdout), *stdout, "{label}");
                    }
                    Err((operation, message)) => {
                        assert_eq!(actual.status.code(), Some(1), "{label}");
                        assert!(actual.stdout.is_empty(), "{label} published a field");
                        let failure: Value = serde_json::from_slice(&actual.stderr).unwrap();
                        assert_eq!(failure["operation"], *operation, "{label}");
                        assert!(
                            failure["message"].as_str().unwrap().ends_with(message),
                            "{label}: {failure}"
                        );
                    }
                }
            }
        }
    }
}

fn seeded_cases(name: &str) -> Vec<Value> {
    let mut state = SEED;
    let mut numbers = |width| {
        (0..width)
            .map(|_| {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                (((state >> 32) % 41) as i64 - 20).to_string()
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut cases = Vec::new();
    let mut add = |width, dims: Option<String>, must_succeed| {
        let args = dims
            .into_iter()
            .flat_map(|dims| ["--dims".to_string(), dims])
            .collect::<Vec<_>>();
        cases.push(json!({
            "args": args, "input": numbers(width), "generated_seed": SEED,
            "failure": if must_succeed { Some(false) } else { None },
        }));
    };
    // Preserve the original seed stream for all four programs before varying shapes.
    for _ in 0..12 {
        match name {
            "scalar" => add(2, None, false),
            "vector" => add(7, None, true),
            "array" => add(4, Some("n=3".into()), true),
            "matrix" => add(8, Some("m=2,k=2,n=2".into()), true),
            _ => panic!("unknown generator {name}"),
        }
    }
    match name {
        "array" => {
            for n in [0, 1, 2, 4, 7, 8, 9, 17, 32, 33, 64, 65] {
                add(n + 1, Some(format!("n={n}")), true);
            }
        }
        "matrix" => {
            for (m, k, n) in [
                (0, 2, 3),
                (2, 3, 0),
                (2, 0, 3),
                (1, 1, 5),
                (1, 5, 1),
                (3, 1, 4),
                (2, 3, 4),
                (4, 3, 2),
                (3, 3, 5),
                (5, 4, 3),
                (7, 8, 9),
                (9, 7, 8),
            ] {
                add(m * k + k * n, Some(format!("m={m},k={k},n={n}")), true);
            }
        }
        _ => {}
    }
    cases
}

fn fixtures() -> Value {
    if let Some(path) = std::env::var_os("TESSERA_CONFORMANCE_REPLAY") {
        let fixtures: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(fixtures["version"], 2);
        return fixtures;
    }
    let mut fixtures: Value = serde_json::from_str(FIXTURES).unwrap();
    let programs = fixtures["programs"].as_array_mut().unwrap();
    for fixture in &mut *programs {
        if fixture.as_object_mut().unwrap().remove("generate") == Some(json!(true)) {
            let generated = seeded_cases(fixture["name"].as_str().unwrap());
            fixture["cases"].as_array_mut().unwrap().extend(generated);
        }
    }
    let trial: Vec<Value> = serde_json::from_str(include_str!(
        "../src/composite/arrays/native_ssa/tests/trial_inputs.json"
    ))
    .unwrap();
    let mut cases: Vec<_> = trial
        .iter()
        .filter(|row| row["name"] == "text")
        .map(|row| json!({"args": [], "input": json!([row["input"]]).to_string()}))
        .collect();
    assert_eq!(cases.len(), 8);
    let text = programs
        .iter_mut()
        .find(|fixture| fixture["name"] == "text")
        .unwrap();
    text["source"] = json!(include_str!("../performance/native-ir/fixtures/text.tes"));
    cases.append(text["cases"].as_array_mut().unwrap());
    text["cases"] = json!(cases);
    fixtures
}

fn recorded_diagnostic(expected: &Value, source: &Path) -> Value {
    // Replace the authored source placeholder in both spans and messages.
    let encoded = serde_json::to_string(source.to_str().unwrap()).unwrap();
    let text = expected
        .to_string()
        .replace("$SOURCE", &encoded[1..encoded.len() - 1]);
    serde_json::from_str(&text).unwrap()
}

fn assert_trace(output: &Output, trace: &Value, source: &Path, label: &str) {
    assert_eq!(
        output.status.code().map(i64::from),
        trace["exit"].as_i64(),
        "{label}"
    );
    assert_eq!(
        output.stdout,
        trace["stdout"].as_str().unwrap().as_bytes(),
        "{label}"
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stderr).unwrap(),
        recorded_diagnostic(&trace["diagnostic"], source),
        "{label}"
    );
}

#[test]
fn four_way_native_conformance() {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR"));
    let Some(helper) = distribution::llvm_helper::for_tests(repository) else {
        return;
    };
    let mut discrepancies = Vec::new();
    let fixtures = fixtures();
    if let Some(path) = std::env::var_os("TESSERA_CONFORMANCE_FIXTURE_RECORD") {
        fs::write(path, serde_json::to_vec_pretty(&fixtures).unwrap()).unwrap();
    }
    let tools = json!({
        "schema": 1,
        "rustc": version("rustc", &["-vV"]),
        "cargo": version("cargo", &["--version"]),
        "cc": version("cc", &["--version"]),
        "as": version("as", &["--version"]),
        "ld": version("ld", &["--version"]),
        "readelf": version("readelf", &["--version"]),
        "tessera_llvm": version(helper.to_str().unwrap(), &["--version"]),
        "cranelift": "0.122.0 (Cargo.lock)",
        "fixture_schema": fixtures["version"],
    });
    eprintln!("native conformance tools: {tools}");
    if let Some(path) = std::env::var_os("TESSERA_CONFORMANCE_TOOL_RECORD") {
        fs::write(path, serde_json::to_vec_pretty(&tools).unwrap()).unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let runtime = root.join("runtime");
    fs::create_dir(&runtime).unwrap();
    let core = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/package_core_v1.c");
    let requirement = root.join("requirement.json");
    fs::write(
        &requirement,
        distribution::build_shared(&runtime, &core, "cc").unwrap(),
    )
    .unwrap();
    for fixture in fixtures["programs"].as_array().unwrap() {
        let name = fixture["name"].as_str().unwrap();
        let source = root.join(format!("{name}.tes"));
        fs::write(&source, fixture["source"].as_str().unwrap()).unwrap();
        let executables: Vec<PathBuf> = ["rust", "cranelift", "llvm"]
            .iter()
            .map(|backend| {
                let exe = root.join(format!("{name}-{backend}"));
                build(&source, &exe, backend, &runtime, &requirement);
                exe
            })
            .collect();
        for (index, case) in fixture["cases"].as_array().unwrap().iter().enumerate() {
            let label = format!("{name} row {index} {case}");
            let expected = invoke(
                Path::new(TESSERA),
                &["run", source.to_str().unwrap()],
                case,
                true,
            );
            if !case["trace"].is_null() {
                assert_trace(&expected, &case["trace"], &source, &label);
            }
            assert!(
                matches!(expected.status.code(), Some(0 | 1)),
                "{label}: {expected:?}"
            );
            if let Some(failure) = case["failure"].as_bool() {
                assert_eq!(
                    !expected.status.success(),
                    failure,
                    "{name} row {index}: interpreter outcome"
                );
            } else if case["generated_seed"].is_null() {
                success(&expected, &format!("{name} row {index}: interpreter"));
            }
            for (backend, exe) in ["stock-rust", "cranelift", "llvm"]
                .into_iter()
                .zip(&executables)
            {
                let actual = invoke(exe, &[], case, true);
                if let Some(mismatch) = compare(&expected, &actual, &format!("{backend}: {label}"))
                {
                    discrepancies.push(mismatch);
                }
            }
            if let Some(stderr) = case["stock_plain_stderr"].as_str() {
                let stock = invoke(&executables[0], &[], case, false);
                assert_eq!(stock.status.code(), Some(1), "{label}");
                assert!(stock.stdout.is_empty(), "{label}");
                assert_eq!(stock.stderr, stderr.as_bytes(), "{label}");
            }
        }
    }
    for row in fixtures["unsupported"].as_array().unwrap() {
        let name = row["name"].as_str().unwrap();
        let file = root.join(format!("unsupported-{name}.tes"));
        fs::write(&file, row["source"].as_str().unwrap()).unwrap();
        if let Some(cases) = row["reference_cases"].as_array() {
            let stock = root.join(format!("{name}-stock"));
            build(&file, &stock, "rust", &runtime, &requirement);
            for case in cases {
                let interpreted = invoke(
                    Path::new(TESSERA),
                    &["run", file.to_str().unwrap()],
                    case,
                    true,
                );
                let actual = invoke(&stock, &[], case, true);
                assert_trace(&interpreted, &case["trace"], &file, name);
                assert_trace(&actual, &case["trace"], &file, name);
            }
        }
        for backend in ["cranelift", "llvm"] {
            let exe = root.join(format!("unsupported-{name}-{backend}"));
            let mut command = Command::new(TESSERA);
            command
                .arg("build")
                .arg(&file)
                .arg("-o")
                .arg(&exe)
                .args(["--backend", backend, "--runtime-dir"])
                .arg(&runtime)
                .arg("--runtime-requirement")
                .arg(&requirement)
                .args(["--json", "--dependency-inventory"]);
            let rejected = output(command, b"");
            assert_eq!(rejected.status.code(), Some(1), "{name} {backend}");
            assert!(
                rejected.stdout.is_empty() && !exe.exists(),
                "{name} {backend}"
            );
            let diagnostic: serde_json::Value = serde_json::from_slice(&rejected.stderr).unwrap();
            assert_eq!(
                diagnostic["class"], "unsupported_target",
                "{name} {backend}: {diagnostic}"
            );
            assert!(
                diagnostic["message"]
                    .as_str()
                    .unwrap()
                    .contains(row["reason"].as_str().unwrap()),
                "{name} {backend}: {diagnostic}"
            );
        }
    }
    assert!(discrepancies.is_empty(), "{}", discrepancies.join("\n"));
}

//! The F64 functions of `std.math`: every digit, with and without FMA (bn-ckec8).
#[path = "support/f64_cases.rs"]
mod f64_cases;

use f64_cases::{TWO, cases, number};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

fn run(source: &str, input: &str) -> std::process::Output {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("x.tes");
    fs::write(&path, source).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["run", path.to_str().unwrap(), "-", "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).unwrap();
    drop(stdin);
    child.wait_with_output().unwrap()
}

fn call(name: &str) -> &'static str {
    if TWO.contains(&name) {
        "(p.0, p.1)"
    } else {
        "(p.0)"
    }
}

/// The bits of each result, from a program that maps the function over a list.
fn results(name: &str, inputs: &[Vec<f64>]) -> Vec<u64> {
    let source = format!(
        "use std.math as math\n\
         main(ps: Seq (F64, F64)) → Seq F64 ← map(p ↦ math.{name}{}, ps)\n",
        call(name)
    );
    let pairs: Vec<_> = inputs
        .iter()
        .map(|it| [it[0], *it.get(1).unwrap_or(&0.0)])
        .collect();
    let output = run(&source, &json!([pairs]).to_string());
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{name}: {said}");
    let text = String::from_utf8(output.stdout).unwrap();
    let text = text.trim().strip_prefix("⟨result: ").unwrap();
    let list: Vec<f64> = serde_json::from_str(text.strip_suffix('⟩').unwrap()).unwrap();
    list.into_iter().map(f64::to_bits).collect()
}

#[test]
fn every_digit_is_that_of_the_list() {
    let mut groups = BTreeMap::<_, (Vec<_>, Vec<_>)>::new();
    for case in cases() {
        if let Some(result) = case.result {
            let group = groups.entry(case.name).or_default();
            group.0.push(case.inputs);
            group.1.push(result);
        }
    }
    assert_eq!(groups.len(), 13);
    for (name, (inputs, expected)) in groups {
        assert!(inputs.len() > 80, "{name}");
        for ((input, expected), found) in inputs.iter().zip(expected).zip(results(name, &inputs)) {
            assert_eq!(
                found,
                expected.to_bits(),
                "{name}{input:?} is not {expected:e}"
            );
        }
    }
}

#[test]
fn a_result_that_is_not_finite_fails_with_its_operands() {
    let mut seen = BTreeMap::<_, usize>::new();
    for case in cases().into_iter().filter(|case| case.result.is_none()) {
        // Each takes a run of its own, so a few of every function.
        let count = seen.entry(case.name).or_default();
        *count += 1;
        if *count > 6 {
            continue;
        }
        let names = ["a", "b"];
        let parameters: Vec<_> = case
            .inputs
            .iter()
            .zip(names)
            .map(|(_, n)| format!("{n}: F64"))
            .collect();
        let arguments = names[..case.inputs.len()].join(", ");
        let source = format!(
            "use std.math as math\nmain({}) → F64 ← math.{}({arguments})\n",
            parameters.join(", "),
            case.name
        );
        let output = run(&source, &json!(case.inputs).to_string());
        assert!(!output.status.success(), "{} {:?}", case.name, case.inputs);
        let shown: Vec<_> = case.inputs.iter().map(f64::to_string).collect();
        let message = format!("{}({}) is not a finite number", case.name, shown.join(", "));
        let said: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert!(
            said["message"].as_str().unwrap().ends_with(&message),
            "{said}, not {message}"
        );
    }
    let names: Vec<_> = seen.into_keys().collect();
    assert_eq!(
        names,
        ["acos", "asin", "exp", "ln", "log10", "log2", "power"]
    );
}

/// The folder of the crate's sources, at the version that Tessera has.
fn sources() -> PathBuf {
    let output = Command::new(std::env::var_os("CARGO").unwrap_or("cargo".into()))
        .args(["metadata", "--offline", "--locked", "--format-version=1"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    let metadata: Value = serde_json::from_slice(&output.stdout).unwrap();
    let packages = metadata["packages"].as_array().unwrap();
    let found = packages.iter().find(|it| it["name"] == "pxfm").unwrap();
    let manifest = Path::new(found["manifest_path"].as_str().unwrap());
    manifest.parent().unwrap().join("src")
}

/// Copy the sources, so that no function asks the processor for FMA any more.
fn without_fma(from: &Path, to: &Path) -> usize {
    fs::create_dir_all(to).unwrap();
    let mut changed = 0;
    for entry in fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let target = to.join(path.file_name().unwrap());
        if path.is_dir() {
            changed += without_fma(&path, &target);
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        let question = "std::arch::is_x86_feature_detected!(";
        changed += text.matches(question).count();
        fs::write(target, text.replace(question, "crate::no_feature!(")).unwrap();
    }
    changed
}

/// The version of `pxfm` for processors without fused multiplication gives the
/// same digits as the one that this machine runs. Both are compiled for
/// x86-64 as such, like the runtime of native programs.
#[test]
#[cfg(target_arch = "x86_64")]
fn processors_without_fma_give_the_same_digits() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let changed = without_fma(&sources(), &root.join("src"));
    assert!(changed > 100, "the crate asks in another way now");
    let library = root.join("src/lib.rs");
    let text = fs::read_to_string(&library).unwrap();
    // After the attributes and documentation of the crate.
    let at = text.find("\nmod ").unwrap();
    let none = "\n#[macro_export]\nmacro_rules! no_feature { ($($it:tt)*) => { false } }\n";
    fs::write(&library, format!("{}{none}{}", &text[..at], &text[at..])).unwrap();
    let main = root.join("main.rs");
    fs::write(&main, include_str!("support/f64_functions.rs")).unwrap();
    let rustc = |arguments: &[&str]| {
        let output = Command::new(std::env::var_os("RUSTC").unwrap_or("rustc".into()))
            .args(["--edition=2024", "-Copt-level=2", "--cap-lints=allow"])
            .args(arguments)
            .current_dir(root)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{said}");
    };
    rustc(&["--crate-type=rlib", "--crate-name=pxfm", "src/lib.rs"]);
    rustc(&["--extern=pxfm=libpxfm.rlib", "-L.", "-omain", "main.rs"]);

    let mut inputs = BTreeMap::<&str, Vec<Vec<f64>>>::new();
    for case in cases().into_iter().filter(|case| case.result.is_some()) {
        inputs.entry(case.name).or_default().push(case.inputs);
    }
    // And ten thousand more for each function, of ordinary size.
    let mut state = 20261226u64;
    let mut unit = || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 11) as f64 / (1u64 << 53) as f64
    };
    for (name, inputs) in &mut inputs {
        for _ in 0..10_000 {
            let (a, b) = (unit(), unit());
            inputs.push(match *name {
                "asin" | "acos" => vec![2.0 * a - 1.0],
                "ln" | "log2" | "log10" => vec![1000.0 * (a + 1e-9)],
                "power" => vec![50.0 * (a + 1e-9), 40.0 * b - 20.0],
                "atan2" => vec![20.0 * a - 10.0, 20.0 * b - 10.0],
                _ => vec![40.0 * a - 20.0],
            });
        }
    }
    for (name, inputs) in &inputs {
        let mut asked = String::new();
        for input in inputs {
            let words: Vec<_> = input
                .iter()
                .map(|it| format!("{:016x}", it.to_bits()))
                .collect();
            asked += &format!("{name} {}\n", words.join(" "));
        }
        fs::write(root.join("asked"), asked).unwrap();
        let output = Command::new(root.join("main"))
            .stdin(fs::File::open(root.join("asked")).unwrap())
            .output()
            .unwrap();
        assert!(output.status.success());
        let text = String::from_utf8(output.stdout).unwrap();
        let there: Vec<_> = text.lines().map(|it| number(it).to_bits()).collect();
        assert_eq!(there.len(), inputs.len());
        for ((input, there), here) in inputs.iter().zip(there).zip(results(name, inputs)) {
            assert_eq!(here, there, "{name}{input:?} depends on the processor");
        }
    }
}

/// The runtime of native programs has the same functions.
#[test]
fn native_programs_have_the_same_version() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let version = |name: &str| {
        let text = fs::read_to_string(root.join(name)).unwrap();
        let manifest: toml::Table = text.parse().unwrap();
        manifest["dependencies"]["pxfm"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let ours = version("Cargo.toml");
    assert!(ours.starts_with('='), "{ours}");
    assert_eq!(version("runtime/native_cpu/Cargo.toml"), ours);
}

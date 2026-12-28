#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

#[path = "../examples/native-runtime-distribution.rs"]
#[allow(dead_code)]
mod distribution;
#[path = "support/rust_backend.rs"]
mod rust_backend;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

#[path = "../runtime/native_cpu/unicode_v1.rs"]
mod unicode;
#[path = "../runtime/native_cpu/utf8_v1.rs"]
mod utf8;

#[test]
fn lowercase_helper_checks_utf8_and_owns_its_published_copy() {
    let before = utf8::accounting::counts();
    let release_calls = utf8::accounting::release_calls();
    let mut source = "AΣ".as_bytes().to_vec();
    let args = [source.as_ptr() as u64, source.len() as u64];
    let mut result = [0u64; 3];
    let mut failure = [71u64; 3];
    assert_eq!(
        unsafe {
            unicode::nc_unicode_lower_v1(args.as_ptr(), result.as_mut_ptr(), failure.as_mut_ptr())
        },
        0
    );
    assert_eq!(failure, [71; 3]);
    assert_eq!(result[2], 0);
    source.fill(0);
    drop(source);
    assert_eq!(
        unsafe { std::slice::from_raw_parts(result[0] as *const u8, result[1] as usize) },
        "aς".as_bytes()
    );
    assert_eq!(utf8::accounting::counts(), (before.0 + 1, before.1));
    unsafe {
        utf8::nc_utf8_release_v1(result.as_ptr(), std::ptr::null_mut(), std::ptr::null_mut())
    };
    assert_eq!(utf8::accounting::counts(), (before.0 + 1, before.1 + 1));
    assert_eq!(utf8::accounting::release_calls(), release_calls + 1);
    let bad = [0xffu8];
    let invalid = [bad.as_ptr() as u64, 1];
    assert_eq!(
        unsafe {
            unicode::nc_unicode_lower_v1(
                invalid.as_ptr(),
                result.as_mut_ptr(),
                failure.as_mut_ptr(),
            )
        },
        0
    );
    assert_eq!(result, [0, 0, 2]);
    utf8::accounting::deny_next();
    let input = [b'A'];
    let args = [input.as_ptr() as u64, 1];
    assert_eq!(
        unsafe {
            unicode::nc_unicode_lower_v1(args.as_ptr(), result.as_mut_ptr(), failure.as_mut_ptr())
        },
        0
    );
    assert_eq!(result, [0, 0, 3]);
    assert_eq!(utf8::accounting::counts(), (before.0 + 1, before.1 + 1));
}

fn run(command: &mut Command, input: &str) -> Output {
    let mut child = command
        .env("CUDA_VISIBLE_DEVICES", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Err(error) = child.stdin.take().unwrap().write_all(input.as_bytes()) {
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    }
    child.wait_with_output().unwrap()
}

fn ok(output: &Output) {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn packaged_contextual_lowercase_matches_interpreter_and_stock() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let runtime = root.join("runtime");
    fs::create_dir(&runtime).unwrap();
    let core = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/package_core_v1.c");
    let requirement = root.join("requirement.json");
    fs::write(
        &requirement,
        distribution::build_shared(&runtime, &core, "cc").unwrap(),
    )
    .unwrap();
    let ordinary_source = root.join("ordinary.tes");
    fs::write(&ordinary_source, "main(x: Int) → Int ← x + 1\n").unwrap();
    for backend in distribution::llvm_helper::backends() {
        let exe = root.join(format!("ordinary-{backend}"));
        ok(&run(
            Command::new(env!("CARGO_BIN_EXE_tessera"))
                .arg("build")
                .arg(&ordinary_source)
                .arg("-o")
                .arg(&exe)
                .args(["--backend", backend, "--runtime-dir"])
                .arg(&runtime)
                .arg("--runtime-requirement")
                .arg(&requirement)
                // An image for the builtin linker has the whole runtime.
                .args(["--linker", "auto", "--symbols"]),
            "",
        ));
        let size = fs::metadata(&exe).unwrap().len();
        let symbols = Command::new("nm").arg(&exe).output().unwrap();
        ok(&symbols);
        let symbol_text = String::from_utf8_lossy(&symbols.stdout);
        // Without names there would be nothing to find.
        assert!(symbol_text.contains("tessera_native_launcher"));
        let has_lower = symbol_text.contains("nc_unicode_lower_v1");
        eprintln!("ordinary scalar {backend}: {size} bytes, unicode lower symbol: {has_lower}");
        assert!(
            !has_lower,
            "ordinary scalar unexpectedly links Unicode lowercase"
        );
        assert!(
            !symbol_text.contains("icu_casemap"),
            "ordinary scalar unexpectedly links ICU case mapping"
        );
        ok(&run(&mut Command::new(&exe), "41"));
    }
    for (name, body) in [
        ("lower", "lower(text)"),
        ("twice", "lower(lower(text))"),
        ("length", "length(lower(text))"),
        (
            "failure",
            "if length(lower(text)) > 0 then quotient(1, 0) else 7",
        ),
    ] {
        let source = root.join(format!("{name}.tes"));
        let result_type = if matches!(name, "lower" | "twice") {
            "String"
        } else {
            "Int"
        };
        fs::write(
            &source,
            format!("use std.text (lower)\nmain(text: String) → {result_type} ← {body}\n"),
        )
        .unwrap();
        let tessera = env!("CARGO_BIN_EXE_tessera");
        let stock = rust_backend::asked().map(|rust| {
            let stock = root.join(format!("{name}-stock"));
            let mut command = Command::new(tessera);
            command.args(["build", "--backend", rust]).arg(&source);
            ok(&run(command.arg("-o").arg(&stock), ""));
            ("stock", stock)
        });
        let mut executables = Vec::new();
        for backend in distribution::llvm_helper::backends() {
            let exe = root.join(format!("{name}-{backend}"));
            ok(&run(
                Command::new(tessera)
                    .arg("build")
                    .arg(&source)
                    .arg("-o")
                    .arg(&exe)
                    .args(["--backend", backend, "--runtime-dir"])
                    .arg(&runtime)
                    .arg("--runtime-requirement")
                    .arg(&requirement),
                "",
            ));
            executables.push((backend, exe));
        }
        if name == "lower" {
            for (backend, exe) in &executables {
                eprintln!(
                    "unicode scalar {backend}: {} bytes",
                    fs::metadata(exe).unwrap().len()
                );
                let symbols = Command::new("nm").arg(exe).output().unwrap();
                ok(&symbols);
                assert!(String::from_utf8_lossy(&symbols.stdout).contains("nc_unicode_lower_v1"));
            }
        }
        for text in [
            "",
            "Σ ΟΣ\u{345} ΟΣ\u{345}Α \u{345}Σ",
            "AΣ’B AΣ’ B 1Σ AΣ1ß ΣΣΣ",
            "İ I É E\u{301} 👩‍💻\u{200b}\u{feff}",
            "A\0Σ",
        ] {
            let input = serde_json::json!([text]).to_string();
            let reference = run(
                Command::new(tessera).arg("run").arg(&source).arg("--json"),
                &input,
            );
            if name == "failure" && !text.is_empty() {
                assert!(!reference.status.success());
            } else {
                ok(&reference);
            }
            for (backend, exe) in stock.iter().chain(&executables) {
                let actual = run(Command::new(exe).arg("--json"), &input);
                assert_eq!(
                    actual.status.code(),
                    reference.status.code(),
                    "{name} {backend} {text:?}"
                );
                assert_eq!(actual.stdout, reference.stdout, "{name} {backend} {text:?}");
                if reference.status.success() {
                    assert_eq!(actual.stderr, reference.stderr, "{name} {backend} {text:?}");
                } else {
                    let expected: serde_json::Value =
                        serde_json::from_slice(&reference.stderr).unwrap();
                    let observed: serde_json::Value =
                        serde_json::from_slice(&actual.stderr).unwrap();
                    assert_eq!(observed, expected, "{name} {backend} {text:?}");
                }
            }
        }
    }
}

/// The runtime and the evaluator for native programs are built from lock files of their
/// own. A crate that differed there could bring other Unicode data than `tessera run`
/// uses, or other digits of an F64.
#[test]
fn the_runtime_locks_the_same_crates_as_the_interpreter() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let locked = |path: &str| {
        let text = fs::read_to_string(root.join(path)).unwrap();
        let lock: toml::Table = text.parse().unwrap();
        let mut found = BTreeMap::<String, BTreeSet<(String, String)>>::new();
        for package in lock["package"].as_array().unwrap() {
            let field = |name| {
                package
                    .get(name)
                    .map_or("", |value| value.as_str().unwrap())
            };
            let version = (field("version").to_owned(), field("checksum").to_owned());
            found
                .entry(field("name").into())
                .or_default()
                .insert(version);
        }
        found
    };
    let interpreter = locked("Cargo.lock");
    // The evaluator has only crates of the main package, besides itself.
    for (name, here) in locked("runtime/evaluator/Cargo.lock") {
        if name != "tessera-evaluator" {
            let known = interpreter.get(&name);
            assert!(
                known.is_some_and(|known| here.is_subset(known)),
                "{name}: the evaluator has {here:?}, the interpreter {known:?}"
            );
        }
    }
    let runtime = locked("runtime/native_cpu/Cargo.lock");
    let shared: Vec<_> = runtime
        .iter()
        .filter_map(|(name, here)| Some((name.as_str(), here, interpreter.get(name)?)))
        .collect();
    for name in [
        "icu_casemap",
        "icu_casemap_data",
        "icu_normalizer",
        "icu_normalizer_data",
        "idna",
        "serde_json",
        "smallvec",
        "url",
    ] {
        assert!(shared.iter().any(|(shared, ..)| *shared == name), "{name}");
    }
    for (name, runtime, interpreter) in shared {
        assert!(
            runtime.is_subset(interpreter),
            "{name}: the runtime has {runtime:?}, the interpreter {interpreter:?}"
        );
    }
}

/// The word counter brings case tables of 48 KB. The provider launcher holds
/// it, and the linker drops it unless the program counts words.
#[test]
fn only_programs_that_count_words_link_the_counter() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let runtime = root.join("runtime");
    fs::create_dir(&runtime).unwrap();
    let project = Path::new(env!("CARGO_MANIFEST_DIR"));
    let core = project.join("runtime/native_cpu/package_core_v1.c");
    let requirement = root.join("requirement.json");
    let required = distribution::build_shared(&runtime, &core, "cc").unwrap();
    fs::write(&requirement, required).unwrap();
    let print = root.join("print.tes");
    let source = "use std.io (printOrFail)\nmain(s: String) → Unit ← printOrFail(s)\n";
    fs::write(&print, source).unwrap();
    let count = project.join("examples/std-word-count-stream.tes");
    for backend in distribution::llvm_helper::backends() {
        for (source, counts) in [(&print, false), (&count, true)] {
            let exe = root.join(format!("{backend}-{counts}"));
            let mut build = Command::new(env!("CARGO_BIN_EXE_tessera"));
            build.arg("build").arg(source).arg("-o").arg(&exe);
            build.args(["--native-effects", "--backend", backend]);
            // An image for the builtin linker has the whole runtime.
            build.args(["--linker", "auto", "--symbols", "--runtime-dir"]);
            build.arg(&runtime).arg("--runtime-requirement");
            ok(&run(build.arg(&requirement), ""));
            let symbols = Command::new("nm").arg(&exe).output().unwrap();
            ok(&symbols);
            let symbols = String::from_utf8_lossy(&symbols.stdout);
            assert!(symbols.contains("tessera_native_launcher"));
            for part in ["icu_casemap", "WordCounter"] {
                assert_eq!(symbols.contains(part), counts, "{backend} {part}");
            }
        }
    }
}

#![cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]

#[path = "native_cli/contracts.rs"]
mod contracts;
#[path = "../examples/native-runtime-distribution.rs"]
#[allow(dead_code)]
mod distribution;
#[path = "native_cli/files.rs"]
mod files;
#[path = "native_cli/flat.rs"]
mod flat;
#[path = "native_cli/provider.rs"]
mod provider;
#[path = "native_cli/snapshots.rs"]
mod snapshots;
#[path = "native_cli/tasks.rs"]
mod tasks;

use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const TESSERA: &str = env!("CARGO_BIN_EXE_tessera");

fn tool(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

fn tool_path(root: &Path, name: &str, clang: bool) -> PathBuf {
    let directory = root.join(name);
    fs::create_dir(&directory).unwrap();
    for tool_name in ["cc", "as", "ld", "readelf"] {
        symlink(tool(tool_name).unwrap(), directory.join(tool_name)).unwrap();
    }
    if clang {
        symlink(tool("clang-23").unwrap(), directory.join("clang-23")).unwrap();
    }
    let found = Command::new("/bin/sh")
        .args([
            "-c",
            "! command -v rustc && ! command -v cargo && ! command -v nm",
        ])
        .env("PATH", &directory)
        .status()
        .unwrap();
    assert!(found.success());
    directory
}

fn call(command: &mut Command, path: &Path, input: &str) -> Output {
    call_bytes(command, path, input.as_bytes())
}

fn call_bytes(command: &mut Command, path: &Path, input: &[u8]) -> Output {
    let mut child = command
        .env("PATH", path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Err(error) = child.stdin.take().unwrap().write_all(input) {
        // Execution-contract refusals may close stdin before reading any input.
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe, "{error}");
    }
    child.wait_with_output().unwrap()
}

fn success(result: &Output) {
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn stock_text_build_uses_rustc_without_cargo() {
    let dir = tempfile::tempdir().unwrap();
    let path = tool_path(dir.path(), "rustc-only", false);
    let sysroot = Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .unwrap();
    success(&sysroot);
    let sysroot = String::from_utf8(sysroot.stdout).unwrap();
    symlink(
        Path::new(sysroot.trim()).join("bin/rustc"),
        path.join("rustc"),
    )
    .unwrap();

    let source = dir.path().join("text.tes");
    let binary = dir.path().join("stock");
    fs::write(
        &source,
        include_str!("../performance/native-ir/fixtures/text.tes"),
    )
    .unwrap();
    let built = Command::new(TESSERA)
        .arg("build")
        .arg(&source)
        .args(["--backend", "rust", "--dependency-inventory", "-o"])
        .arg(&binary)
        .env("PATH", &path)
        .output()
        .unwrap();
    success(&built);
    let inventory: serde_json::Value = serde_json::from_slice(&built.stdout).unwrap();
    assert_eq!(
        inventory["runtime_components"],
        serde_json::json!([
            "array_view",
            "checked_stdio",
            "scalar_driver",
            "scalar_text_input",
            "scalar_values"
        ])
    );

    let actual = call(Command::new(&binary).arg("--json"), &path, r#"["\ud800"]"#);
    let expected = call(
        Command::new(TESSERA).arg("run").arg(source).arg("--json"),
        &path,
        r#"["\ud800"]"#,
    );
    assert_eq!(actual.status.code(), Some(1));
    assert_eq!(
        (actual.status, actual.stdout),
        (expected.status, expected.stdout)
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&actual.stderr).unwrap(),
        serde_json::from_slice::<serde_json::Value>(&expected.stderr).unwrap()
    );
}

#[test]
fn native_cli_builds_and_runs_with_no_rust_toolchain_on_path() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = root.join("main.tes");
    fs::write(
        &source,
        "use helper (twice)\nmain(x, y) : Int × Int → Int ← if x < 0 then x else twice(quotient(x, y))\n",
    ).unwrap();
    fs::write(
        root.join("helper.tes"),
        "pub twice(x) : Int → Int ← x + x\n",
    )
    .unwrap();
    fs::write(root.join("vector.tes"), "f(xs) ← xs → positive → sum\n").unwrap();
    // The deployment fixture: `frequencies` is unreachable from `main`.
    fs::write(
        root.join("take.tes"),
        include_str!("fixtures/native-deployment/numerical.tes"),
    )
    .unwrap();
    fs::write(
        root.join("array.tes"),
        "f(xs) : Matrix Int 2 0 → Matrix Int 2 0 ← xs\n",
    )
    .unwrap();
    fs::write(
        root.join("matrix.tes"),
        "main(x,y) : Matrix Int k m × Matrix Int k n → Matrix Int m n ← (x → transpose) @ y\n",
    )
    .unwrap();
    let unsupported = root.join("unsupported.tes");
    fs::write(
        &unsupported,
        "use std.io (print)\nf(s) : String → Result Unit IOError ← print(s)\n",
    )
    .unwrap();
    let frozen: Vec<serde_json::Value> = serde_json::from_str(include_str!(
        "../src/composite/arrays/native_ssa/tests/trial_inputs.json"
    ))
    .unwrap();
    let frozen_text = frozen
        .iter()
        .filter(|row| row["name"] == "text")
        .map(|row| serde_json::to_vec(&serde_json::json!([row["input"]])).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(frozen_text.len(), 8);
    type TextCase<'a> = (&'a str, &'a str, &'a [&'a [u8]]);
    let text_cases: &[TextCase<'_>] = &[
        (
            "text",
            include_str!("../performance/native-ir/fixtures/text.tes"),
            &[
                br#"[""]"#,
                br#"["abc"]"#,
                br#"["abcx"]"#,
                "[\"e\u{301}♥\"]".as_bytes(),
                br#"["a\u0000b\u03bb"]"#,
                br#"["\ud83d\udc08\ud83d\udc08"]"#,
                br#"["   "]"#,
                "[\"λ\\n🍐💛\"]".as_bytes(),
                br#"["\ud800"]"#,
                b"[\"\xff\"]",
                b"[\"x\0y\"]",
                b"[",
                b"{}",
                b"[42]",
                b"[]",
                br#"["x","y"]"#,
                br#"["x"] trailing"#,
            ],
        ),
        (
            "substring",
            "main(text) : String → String ← slice(1, 3, text)\n",
            &["[\"a😀\\u0000é\"]".as_bytes(), br#"["ab"]"#, br#"["abc"]"#],
        ),
        (
            "byte-boundaries",
            "use std.text (sliceBytes)\nmain(text, start, end) : String × Int × Int → Int ←\n  match sliceBytes(text, start, end)\n    Ok(part) → length(part)\n    Err(_) → -1\n",
            &[
                "[\"a😀\\u0000\",1,6]".as_bytes(),
                "[\"a😀\",2,5]".as_bytes(),
                br#"["a",-1,0]"#,
                br#"["",0,0]"#,
                br#"["x",0.0,1]"#,
            ],
        ),
        (
            "split-count",
            "use std.text (split)\nmain(text, sep) : String × String → Int ←\n  match split(text, sep)\n    Ok(fields) → length(fields)\n    Err(_) → -1\n",
            &[
                br#"["\u0000a\u0000\u0000","\u0000"]"#,
                br#"["",","]"#,
                br#"["abc",""]"#,
                "[\"😀😀é\",\"😀\"]".as_bytes(),
            ],
        ),
    ];
    for (name, source, _) in text_cases {
        fs::write(root.join(format!("{name}.tes")), source).unwrap();
    }
    fs::write(
        root.join("fusion.tes"),
        "main(x,k) : Vec Int n × Int → Int ← sum ((x + k) * k)\n",
    )
    .unwrap();
    fs::write(
        root.join("reuse.tes"),
        "main(x) : Vec Int n → Vec Int n ← ((x + x) + x) + x\n",
    )
    .unwrap();
    // Flat named records: two helper calls, reordered vector fields, and a
    // published field that is also the boundary of a fused region.
    fs::write(
        root.join("helpers.tes"),
        include_str!("fixtures/backends/repeated-helper.tes"),
    )
    .unwrap();
    fs::write(
        root.join("products.tes"),
        include_str!("fixtures/backends/record.tes"),
    )
    .unwrap();
    fs::write(
        root.join("fields.tes"),
        "main(a) : Vec Int n → ⟨x: Vec Int n ∥ s: Int⟩ ←\n  b ← (a + a) * a\n  ⟨x: b ∥ s: sum (b + a)⟩\n",
    )
    .unwrap();
    // Nested products and tuples still refuse before publication.
    let refused_products = [
        (
            "nested-vector",
            "main(xs) ←\n  ⟨outer: ⟨total: sum xs ∥ size: length xs⟩ ∥ n: length xs⟩\n",
            "native vectors require one flat result or a flat named record",
        ),
        (
            "tuple-vector",
            "main(xs) ← (sum xs, length xs)\n",
            "native vectors require one flat result or a flat named record",
        ),
        (
            "nested-array",
            "main(a,b) : Vec Int n × Vec Int m → ⟨p: ⟨q: Vec Int n⟩ ∥ r: Vec Int m⟩\n  ← ⟨p: ⟨q: a⟩ ∥ r: b⟩\n",
            "native arrays require one flat result or a flat named record",
        ),
        (
            "tuple-array",
            "main(a,b) : Vec Int n × Vec Int m → (Vec Int n, Vec Int m) ← (a, b)\n",
            "native arrays require one flat result or a flat named record",
        ),
        (
            "owned-field",
            "main(s) : String → ⟨a: String ∥ n: Int⟩ ← ⟨a: s ∥ n: length s⟩\n",
            "native SSA requires one scalar result",
        ),
    ];
    for (name, source, _) in refused_products {
        fs::write(root.join(format!("{name}.tes")), source).unwrap();
    }
    fs::write(
        root.join("effect.tes"),
        "use std.io (printOrFail as print)\nmain(x) : String → Unit ← print(x)\n",
    )
    .unwrap();
    let runtime = root.join("runtime");
    fs::create_dir(&runtime).unwrap();
    let core = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/package_core_v1.c");
    let requirement = root.join("requirement.json");
    fs::write(
        &requirement,
        distribution::build(&runtime, &core, "cc").unwrap(),
    )
    .unwrap();
    let runtime_requirement: serde_json::Value =
        serde_json::from_slice(&fs::read(&requirement).unwrap()).unwrap();
    assert!(
        runtime_requirement["identity"]["features"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f == "text")
    );
    let mut missing_text = runtime_requirement;
    missing_text["identity"]["features"]
        .as_array_mut()
        .unwrap()
        .retain(|f| f != "text");
    let missing_text_requirement = root.join("no-text-requirement.json");
    fs::write(&missing_text_requirement, missing_text.to_string()).unwrap();

    let stock = root.join("stock");
    success(
        &Command::new(TESSERA)
            .arg("build")
            .arg(&source)
            .arg("-o")
            .arg(&stock)
            .output()
            .unwrap(),
    );
    let no_clang = tool_path(root, "no-clang", false);
    let clang = tool("clang-23").map(|_| tool_path(root, "llvm-tools", true));
    let build = |backend: &str, input: &Path, destination: &Path, path: &Path| {
        let mut command = Command::new(TESSERA);
        command
            .arg("build")
            .arg(input)
            .arg("-o")
            .arg(destination)
            .args(["--backend", backend, "--runtime-dir"])
            .arg(&runtime)
            .arg("--runtime-requirement")
            .arg(&requirement)
            .env("PATH", path)
            .env("CUDA_VISIBLE_DEVICES", "");
        command
    };
    let mut dumps = BTreeMap::new();
    let mut compare_dump = |name, text: &str| {
        if let Some(previous) = dumps.insert(name, text.to_owned()) {
            assert_eq!(previous, text, "{name}");
        }
    };
    for (backend, path) in [
        (
            "cranelift",
            cfg!(feature = "native-cranelift").then_some(no_clang.as_path()),
        ),
        ("llvm", clang.as_deref()),
    ] {
        let Some(path) = path else { continue };
        let destination = root.join(backend);
        flat::verify(root, backend, path, &build);
        contracts::verify(root, backend, path, &build);
        tasks::verify(root, backend, path, &build);
        provider::verify(root, backend, path, |source, dest| {
            build(backend, source, dest, path)
        });
        files::verify(root, backend, path, |source, dest| {
            build(backend, source, dest, path)
        });
        let dump = root.join(format!("{backend}.ssa"));
        let result = build(backend, &source, &destination, path)
            .arg("--dump-ssa")
            .arg(&dump)
            .args([
                "--dependency-inventory",
                "--build-timings",
                "--native-fusion",
            ])
            .output()
            .unwrap();
        success(&result);
        let inventory: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(inventory["backend"], backend);
        assert_eq!(inventory["target_cpu"], "x86-64-baseline");
        assert_eq!(inventory["launcher"], "native-launcher-v1");
        assert_eq!(
            inventory["runtime_components"],
            serde_json::json!(["cpu-core-v1"])
        );
        assert!(
            inventory["system_libraries"]
                .as_array()
                .unwrap()
                .iter()
                .all(|lib| {
                    let name = lib.as_str().unwrap().to_ascii_lowercase();
                    !name.contains("cuda") && !name.contains("nvidia")
                })
        );
        let timing: serde_json::Value = serde_json::from_slice(&result.stderr).unwrap();
        assert_eq!(timing["backend"], backend);
        for stage in [
            "source",
            "lower_verify",
            "runtime_validate",
            "toolchain_probe",
            "object_emit",
            "metadata_assemble",
            "link_publish",
        ] {
            assert!(timing["stages_ns"][stage].is_u64(), "{timing}");
        }
        let text = fs::read_to_string(&dump).unwrap();
        assert!(text.contains("checked.div"), "{text}");
        assert!(text.contains("helper.tes"), "{text}");
        assert!(text.contains("fusion=not-applicable"), "{text}");
        compare_dump("scalar", &text);

        let snapshot_dump = snapshots::verify(
            root,
            &source,
            &destination,
            &stock,
            backend,
            path,
            |input, output| build(backend, input, output, path),
        );
        compare_dump("snapshots", &snapshot_dump);

        for input in ["6 3", "-7 0", "1 0", "9223372036854775807 1", "one two"] {
            let expected = call(Command::new(&stock).arg("--json"), path, input);
            let actual = call(Command::new(&destination).arg("--json"), path, input);
            assert_eq!(actual.status, expected.status, "{input}");
            assert_eq!(actual.stdout, expected.stdout, "{input}");
            if !actual.status.success() {
                let parse =
                    |bytes: &[u8]| serde_json::from_slice::<serde_json::Value>(bytes).unwrap();
                assert_eq!(parse(&actual.stderr), parse(&expected.stderr), "{input}");
            }
        }
        let original = fs::read(&destination).unwrap();
        let rerun = build(backend, &source, &destination, path)
            .output()
            .unwrap();
        assert!(!rerun.status.success());
        assert_eq!(fs::read(&destination).unwrap(), original);

        let rejected = root.join("rejected");
        let error = build(backend, &source, &rejected, path)
            .arg("--dump-ssa")
            .arg(&dump)
            .output()
            .unwrap();
        assert!(!error.status.success() && !rejected.exists());
        assert_eq!(fs::read_to_string(&dump).unwrap(), text);
        let matrix_rows: &[(&str, &[&str])] = &[
            ("1 2 3 4 5 6 7 8", &["--dims", "m=2,k=2,n=2"]),
            ("", &["--dims", "m=2,k=0,n=3"]),
            ("9223372036854775807 2", &["--dims", "m=1,k=1,n=1"]),
            ("9223372036854775807 1 1 1", &["--dims", "m=1,k=2,n=1"]),
            ("bad", &["--dims", "m=1,k=1,n=1"]),
            ("1", &["--max-work=0"]),
        ];
        for (name, rows) in [
            ("matrix", matrix_rows),
            ("array", &[("", &[][..]), ("bad", &["--max-work=0"])][..]),
            (
                "vector",
                &[("-1 2 3", &[][..]), ("9223372036854775807 1", &[])][..],
            ),
            (
                "fusion",
                &[
                    ("1 2 3 2", &[][..]),
                    ("4611686018427387904 9223372036854775807 2", &[]),
                ][..],
            ),
            ("reuse", &[("1 2 3", &[][..])][..]),
            (
                "helpers",
                &[
                    ("1 2 3", &["--dims", "n=1,m=2"][..]),
                    ("", &["--dims", "n=0,m=0"]),
                    ("3e38 1 2", &["--dims", "n=1,m=2"]),
                    ("1 2 3e38", &["--dims", "n=1,m=2"]),
                    ("1 2", &["--dims", "n=1,m=2"]),
                    ("1 2 3", &["--max-work=0"]),
                ][..],
            ),
            (
                "products",
                &[
                    ("1 2", &[][..]),
                    ("", &[]),
                    ("9223372036854775807 1", &[]),
                    ("bad", &[]),
                ][..],
            ),
            (
                "fields",
                &[
                    ("1 2 3", &[][..]),
                    ("", &[]),
                    ("4611686018427387904 1", &[]),
                    ("3037000500 1", &[]),
                    ("1 4611686018427387904", &[]),
                ][..],
            ),
            (
                "take",
                &[
                    ("1 2 3 400", &[][..]),
                    ("1 2", &[]),
                    ("", &[]),
                    ("9223372036854775807 1 7", &[]),
                    ("1 2 3 9223372036854775807 9223372036854775807", &[]),
                ][..],
            ),
        ] {
            let input_source = root.join(format!("{name}.tes"));
            let executable = root.join(format!("{backend}-{name}"));
            let mut command = build(backend, &input_source, &executable, path);
            let dump = root.join(format!("{backend}-{name}.ssa"));
            if matches!(name, "fusion" | "vector" | "array" | "take" | "fields") {
                command.arg("--native-fusion");
            }
            let explain = matches!(
                name,
                "fusion" | "vector" | "reuse" | "array" | "take" | "products" | "fields"
            );
            if explain {
                command.arg("--dump-ssa").arg(&dump);
            }
            let result = command.arg("--dependency-inventory").output().unwrap();
            success(&result);
            if explain {
                let text = fs::read_to_string(dump).unwrap();
                compare_dump(name, &text);
                assert!(text.contains("comparison-path=ordered"), "{text}");
                let explanations: &[&str] = match name {
                    "fusion" => &[
                        "fn3 \"fused_slot2\"",
                        "fusion=selected regions=1",
                        "fusion-region stages=1..4 kernel=fn3 operand-slots=[0, 1] result=sum result-slot=4",
                        "fusion-barrier start=0 before=0 reason=input-admission",
                        "fusion-fallback=ordered reason=dense-input-shapes-differ",
                        "fusion-failure-replay=source-stage-order then logical-lane-order",
                        "ordered: stage=3 result-slot=4 sum kernel=fn2 operand-slots=[3]",
                        "runtime-reuse=refused reason=FusionMetadata",
                    ],
                    "vector" => &[
                        "fusion=no-eligible-region regions=0",
                        "fusion-barrier start=0 before=0 reason=filter",
                        "runtime-reuse=refused reason=Unsupported",
                    ],
                    "array" => &[
                        "fusion=no-eligible-region regions=0",
                        "ordered: publish slot=0",
                        "runtime-reuse=eligible candidates=0",
                    ],
                    "take" => &[
                        "fn0 \"slot2_sum\"",
                        "fusion=no-eligible-region regions=0",
                        "fusion-barrier start=0 before=0 reason=take-view",
                        "ordered: stage=0 result-slot=1 take-view source-slot=0 prefix=3 checked-length",
                        "ordered: stage=1 result-slot=2 sum kernel=fn0 operand-slots=[1]",
                        "runtime-reuse=refused reason=Unsupported",
                    ],
                    "products" => &[
                        "ordered: publish fields after success in source order: size=slot2, total=slot1",
                    ],
                    "fields" => &[
                        "fusion=selected regions=2",
                        "fusion-region stages=0..2 kernel=fn4 operand-slots=[0] result=dense result-slot=2",
                        "fusion-region stages=2..4 kernel=fn5 operand-slots=[2, 0] result=sum result-slot=4",
                        "ordered: publish fields after success in source order: x=slot2, s=slot4",
                    ],
                    "reuse" => &[
                        "fusion=disabled regions=0",
                        "runtime-reuse=eligible candidates=1",
                        "runtime-reuse-candidate stage=2 source-slot=1",
                        "runtime-reuse-requires=owned-buffer-with-matching-length",
                    ],
                    _ => unreachable!(),
                };
                for explanation in explanations {
                    assert!(text.contains(explanation), "{explanation}\n{text}");
                }
                if name == "take" {
                    // Only `main`'s sum kernel is emitted; the unreachable
                    // `frequencies` helper never enters the module or the
                    // artifact.
                    assert_eq!(text.matches("\nfn").count(), 1, "{text}");
                    assert!(!text.contains("frequencies") && !text.contains("unselected"));
                    let artifact = fs::read(&executable).unwrap();
                    for absent in [&b"frequencies"[..], b"unselected", b"nc_table_i64", b"tessera_fn_1"] {
                        assert!(
                            !artifact.windows(absent.len()).any(|w| w == absent),
                            "{}",
                            String::from_utf8_lossy(absent)
                        );
                    }
                    assert!(artifact.windows(12).any(|w| w == b"tessera_fn_0"));
                }
            }
            let inventory: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
            assert_eq!(inventory["launcher"], "native-launcher-v1");
            assert_eq!(inventory["backend"], backend);
            assert!(
                inventory["system_libraries"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|lib| {
                        let name = lib.as_str().unwrap().to_ascii_lowercase();
                        !name.contains("cuda") && !name.contains("nvidia")
                    })
            );
            for (input, args) in rows {
                let expected = call(
                    Command::new(TESSERA)
                        .arg("run")
                        .arg(&input_source)
                        .args(*args)
                        .arg("--json"),
                    path,
                    input,
                );
                let actual = call(
                    Command::new(&executable).args(*args).arg("--json"),
                    path,
                    input,
                );
                assert_eq!(actual.status, expected.status, "{name}: {input:?} {args:?}");
                assert_eq!(actual.stdout, expected.stdout, "{name}: {input:?} {args:?}");
                assert_eq!(actual.stderr, expected.stderr, "{name}: {input:?} {args:?}");
                if !actual.status.success() {
                    assert!(actual.stdout.is_empty());
                }
            }
        }
        for (name, _, rows) in text_cases {
            let input_source = root.join(format!("{name}.tes"));
            let executable = root.join(format!("{backend}-{name}"));
            success(
                &build(backend, &input_source, &executable, path)
                    .output()
                    .unwrap(),
            );
            let frozen = if *name == "text" {
                frozen_text.as_slice()
            } else {
                &[]
            };
            for input in rows.iter().copied().chain(frozen.iter().map(Vec::as_slice)) {
                for flags in [&[][..], &["--json"][..]] {
                    let expected = call_bytes(
                        Command::new(TESSERA)
                            .arg("run")
                            .arg(&input_source)
                            .args(flags),
                        path,
                        input,
                    );
                    let actual = call_bytes(Command::new(&executable).args(flags), path, input);
                    assert_eq!(
                        (actual.status, actual.stdout, actual.stderr),
                        (expected.status, expected.stdout, expected.stderr),
                        "{backend} {name} {} {flags:?}",
                        String::from_utf8_lossy(input)
                    );
                }
            }
            if *name == "text" {
                let input_file = root.join("text.json");
                fs::write(&input_file, br#"["a\u0000b\u03bb"]"#).unwrap();
                let expected = call(
                    Command::new(TESSERA)
                        .arg("run")
                        .arg(&input_source)
                        .arg(&input_file),
                    path,
                    "",
                );
                let actual = call(Command::new(&executable).arg(&input_file), path, "");
                success(&expected);
                success(&actual);
                assert_eq!(actual.stdout, expected.stdout);
            }
            if matches!(*name, "text" | "split-count") {
                for memory in ["--max-memory=0", "--max-memory=7", "--max-memory=100"] {
                    let input = if *name == "text" {
                        r#"["a\u0000b"]"#
                    } else {
                        r#"["a",","]"#
                    };
                    let expected = call(
                        Command::new(TESSERA)
                            .arg("run")
                            .arg(&input_source)
                            .args([memory, "--json"]),
                        path,
                        input,
                    );
                    let actual = call(
                        Command::new(&executable).args([memory, "--json"]),
                        path,
                        input,
                    );
                    assert_eq!(
                        (actual.status, actual.stdout, actual.stderr),
                        (expected.status, expected.stdout, expected.stderr),
                        "{backend} {name} {memory}"
                    );
                }
            }
        }
        let reject = || {
            build(backend, &unsupported, &rejected, path)
                .arg("--json")
                .output()
                .unwrap()
        };
        let error = reject();
        assert!(!error.status.success() && !rejected.exists());
        assert_eq!(error.stderr, reject().stderr);
        assert!(
            String::from_utf8_lossy(&error.stderr)
                .contains("ordered host effects are not supported")
        );
        for fixture in ["concurrent-pair.tes", "native-task-owners.tes"] {
            let source = Path::new("tests/fixtures/tasks").join(fixture);
            let task = build(backend, &source, &rejected, path)
                .arg("--json")
                .output()
                .unwrap();
            assert_eq!(task.status.code(), Some(1), "{backend}: {fixture}");
            assert!(task.stdout.is_empty() && !rejected.exists());
            let failure: serde_json::Value = serde_json::from_slice(&task.stderr).unwrap();
            assert_eq!(failure["class"], "unsupported_target");
            assert_eq!(failure["target"], "native-ssa");
            assert_eq!(
                failure["message"],
                "ordered host effects are not supported by native SSA"
            );
        }
        let no_text = Command::new(TESSERA)
            .arg("build")
            .arg(root.join("text.tes"))
            .arg("-o")
            .arg(&rejected)
            .args(["--backend", backend, "--runtime-dir"])
            .arg(&runtime)
            .arg("--runtime-requirement")
            .arg(&missing_text_requirement)
            .arg("--json")
            .env("PATH", path)
            .output()
            .unwrap();
        assert!(!no_text.status.success() && !rejected.exists());
        assert!(
            String::from_utf8_lossy(&no_text.stderr)
                .contains("packaged runtime does not advertise text")
        );
        let effect = build(backend, &root.join("effect.tes"), &rejected, path)
            .arg("--native-fusion")
            .arg("--json")
            .output()
            .unwrap();
        assert!(!effect.status.success() && !rejected.exists());
        assert!(String::from_utf8_lossy(&effect.stderr).contains("ordered host effects"));
        for (name, _, message) in refused_products {
            let refusal = build(backend, &root.join(format!("{name}.tes")), &rejected, path)
                .arg("--json")
                .output()
                .unwrap();
            assert_eq!(refusal.status.code(), Some(1), "{backend}: {name}");
            assert!(refusal.stdout.is_empty() && !rejected.exists(), "{name}");
            let failure: serde_json::Value = serde_json::from_slice(&refusal.stderr).unwrap();
            assert_eq!(failure["class"], "unsupported_target", "{name}");
            assert!(
                failure["message"].as_str().unwrap().contains(message),
                "{name}: {failure}"
            );
        }
    }
    for (backend, message) in [
        ("llvm", "clang-23"),
        ("cranelift", "without the native-cranelift feature"),
    ] {
        if backend == "cranelift" && cfg!(feature = "native-cranelift") {
            continue;
        }
        let destination = root.join("unavailable");
        let missing = || {
            build(backend, &source, &destination, &no_clang)
                .arg("--json")
                .output()
                .unwrap()
        };
        let error = missing();
        assert!(!error.status.success() && !destination.exists());
        assert_eq!(error.stderr, missing().stderr);
        assert!(String::from_utf8_lossy(&error.stderr).contains(message));
    }

    let mut old_requirement: serde_json::Value =
        serde_json::from_slice(&fs::read(&requirement).unwrap()).unwrap();
    old_requirement["components"] = serde_json::json!(["cpu-core-v1", "scalar-launcher-v1"]);
    let scalar_requirement = root.join("scalar-requirement.json");
    fs::write(&scalar_requirement, old_requirement.to_string()).unwrap();
    let rejected = root.join("wrong-package");
    let error = Command::new(TESSERA)
        .arg("build")
        .arg(root.join("matrix.tes"))
        .arg("-o")
        .arg(&rejected)
        .args(["--backend", "llvm", "--runtime-dir"])
        .arg(&runtime)
        .arg("--runtime-requirement")
        .arg(&scalar_requirement)
        .env("PATH", &no_clang)
        .output()
        .unwrap();
    assert!(!error.status.success() && !rejected.exists());
    assert!(
        String::from_utf8_lossy(&error.stderr)
            .contains("must select cpu-core-v1 and native-launcher-v1")
    );

    let launcher = runtime.join("launcher-v1.o");
    let mut bytes = fs::read(&launcher).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&launcher, bytes).unwrap();
    let rejected = root.join("corrupt-launcher");
    let error = build("llvm", &source, &rejected, &no_clang)
        .arg("--json")
        .output()
        .unwrap();
    assert!(!error.status.success() && !rejected.exists());
    assert!(String::from_utf8_lossy(&error.stderr).contains("launcher-v1.o"));
}

#![cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]

#[path = "support/builds.rs"]
mod builds;

use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    fs,
    io::{self, Write},
    os::unix::{ffi::OsStrExt, process::CommandExt},
    path::Path,
    process::{Command, Output, Stdio},
};
use tessera::modules::{DirectoryProvider, EffectBindings, EffectGrants, Project};

#[path = "support/clean_cpu.rs"]
mod clean_cpu;

const COUNTER: &str = include_str!("../examples/std-word-count-stream.tes");
const WHOLE_FILE_COUNTER: &str = include_str!("../examples/std-word-count-cli.tes");
const STORE: &str = include_str!("../examples/persistent-store.tes");

fn run(command: &mut Command, input: &str) -> Output {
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

fn success(result: Output) -> String {
    assert!(result.status.success(), "{result:?}");
    assert!(result.stderr.is_empty(), "{result:?}");
    String::from_utf8(result.stdout).unwrap()
}

fn failure(result: &Output) -> Value {
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    assert!(result.stdout.is_empty(), "{result:?}");
    serde_json::from_slice(&result.stderr).unwrap()
}

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_tessera"))
}

#[test]
fn ordered_native_build_rejects_file_channels_without_an_artifact() {
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("groups");
    let result = cli()
        .args([
            "build",
            "--backend",
            "rust",
            "tests/fixtures/tasks/concurrent-deadline.tes",
            "--json",
            "-o",
        ])
        .arg(&binary)
        .output()
        .unwrap();
    let diagnostic = failure(&result);
    assert_eq!(diagnostic["class"], "unsupported_target");
    assert_eq!(diagnostic["target"], "cpu");
    assert_eq!(diagnostic["operation"], "openFile");
    assert!(diagnostic["declaration"]["line"].is_number());
    assert!(!binary.exists());
}

#[test]
fn ssa_cli_refuses_file_streams_before_publishing_an_artifact() {
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("pull");
    let dump = dir.path().join("pull.ssa");
    for backend in ["llvm", "cranelift"] {
        if backend == "cranelift" && !cfg!(feature = "native-cranelift") {
            continue;
        }
        for mode in ["--native-fusion", "--native-snapshots"] {
            let result = cli()
                .args([
                    "build",
                    "tests/fixtures/native-deployment/file-pulls.tes",
                    "--only",
                    "zero",
                    mode,
                    "--json",
                    "--backend",
                    backend,
                    "--dump-ssa",
                ])
                .arg(&dump)
                .arg("--runtime-dir")
                .arg(dir.path())
                .arg("--runtime-requirement")
                .arg(dir.path().join("missing-requirement.json"))
                .arg("-o")
                .arg(&binary)
                .output()
                .unwrap();
            let diagnostic = failure(&result);
            assert_eq!(
                diagnostic["class"], "unsupported_target",
                "{backend} {mode}"
            );
            assert!(
                diagnostic["message"]
                    .as_str()
                    .unwrap()
                    .contains("does not support effects or tasks"),
                "{backend} {mode}: {diagnostic}"
            );
            assert!(!binary.exists() && !dump.exists());
        }
    }
}

#[test]
fn rows_with_effects_use_ordered_grants_and_failure_order() {
    builds::backends().into_iter().for_each(rows_with_effects);
}

fn rows_with_effects(backend: &str) {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("report.tes");
    let binary = directory.path().join("report");
    fs::write(
        &source,
        r#"use std.io (printOrFail)

main(rows: Seq Int) → Seq Int ← map(emit, rows)

emit(row: Int) → Int ←
  _ ← printOrFail(f"{row}")
  quotient(4, row)
"#,
    )
    .unwrap();

    let inventory = build(backend, &source, &binary, None);
    for component in ["ordered_bindings", "process_stdout"] {
        assert_ne!(has(&inventory, component), Some(false), "{inventory}");
    }
    // Missing grants can terminate the process before it reads stdin.
    // Stage malformed input before spawning so denial cannot race a pipe write.
    let malformed = directory.path().join("malformed");
    fs::write(&malformed, "invalid input").unwrap();
    let denied = Command::new(&binary)
        .arg("--json")
        .stdin(fs::File::open(malformed).unwrap())
        .output()
        .unwrap();
    let diagnostic = failure(&denied);
    assert_eq!(diagnostic["class"], "missing_provider");
    assert_eq!(diagnostic["operation"], "io.stdout");

    let input = "[[2,0,4]]";
    let interpreted = run(
        cli().arg("run").arg(&source).args(["--json", "--stdout"]),
        input,
    );
    let native = run(Command::new(&binary).args(["--json", "--stdout"]), input);
    assert_eq!(native.status.code(), Some(1), "{native:?}");
    assert_eq!(native.status.code(), interpreted.status.code());
    assert_eq!(native.stdout, b"2\n0\n");
    assert_eq!(native.stdout, interpreted.stdout);
    assert_eq!(
        serde_json::from_slice::<Value>(&native.stderr).unwrap(),
        serde_json::from_slice::<Value>(&interpreted.stderr).unwrap(),
    );
}

fn build(backend: &str, source: &Path, binary: &Path, entry: Option<&str>) -> Value {
    let mut command = cli();
    command
        .args(["build", "--backend", backend])
        .arg(source)
        .arg("-o")
        .arg(binary)
        .args(["--dependency-inventory", "--json"]);
    if let Some(entry) = entry {
        command.args(["--only", entry]);
    }
    let report: Value = serde_json::from_str(&success(command.output().unwrap())).unwrap();
    clean_cpu::verify(binary, &report).unwrap();
    report
}

/// Whether a Rust build has this part of the runtime. Other builds do not list
/// their parts.
fn has(report: &Value, component: &str) -> Option<bool> {
    let components = report["runtime_components"].as_array().unwrap();
    let rust = *components != [json!("cpu-core-v1")];
    rust.then(|| components.contains(&json!(component)))
}

fn root_flag(path: &Path) -> std::ffi::OsString {
    let mut flag = std::ffi::OsString::from("--fs-root=");
    flag.push(path);
    flag
}

fn deployed(binary: &Path, report: &Value, data: &Path, isolated: bool) -> Command {
    let (mut command, root) = if isolated {
        (
            clean_cpu::command_with_storage(binary, report, data),
            Path::new("/data"),
        )
    } else {
        let mut command = Command::new(binary);
        command
            .current_dir(binary.parent().unwrap())
            .env_clear()
            .env("PATH", "");
        (command, data)
    };
    command.arg(root_flag(root)).arg("--json");
    command
}

fn require_directory(path: &Path, atomic: bool) -> bool {
    let result = DirectoryProvider::open_root(path).and_then(|provider| {
        if atomic {
            provider.with_atomic_replacement()
        } else {
            Ok(provider)
        }
    });
    match result {
        Ok(_) => true,
        Err(error) if error.kind() == io::ErrorKind::Unsupported => {
            eprintln!("directory provider prerequisite unavailable: {error}");
            false
        }
        Err(error) => panic!("{error}"),
    }
}

#[test]
fn deployed_counter_and_store_match_reference_without_build_tree() {
    for backend in builds::backends() {
        ordered_apps(backend, false);
    }
}

#[test]
#[ignore = "release gate: requires bubblewrap, unprivileged namespaces and a supported local filesystem"]
fn ordered_apps_in_clean_cpu_namespace() {
    whole_file_word_count("rust", true);
    ordered_apps("rust", true);
    package_ceiling_denial("rust", true);
}

#[test]
fn deployed_whole_file_word_count_matches_interpreter_without_build_tree() {
    for backend in builds::backends() {
        whole_file_word_count(backend, false);
    }
}

fn whole_file_word_count(backend: &str, isolated: bool) {
    let source = tempfile::tempdir().unwrap();
    let deploy = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    if !require_directory(data.path(), false) {
        assert!(!isolated, "release gate requires a supported directory");
        return;
    }
    let app = source.path().join("word.tes");
    fs::write(&app, WHOLE_FILE_COUNTER).unwrap();
    fs::write(
        source.path().join("textFormats.tes"),
        include_str!("../examples/textFormats.tes"),
    )
    .unwrap();
    let binary = deploy.path().join("word");
    let inventory = build(backend, &app, &binary, None);
    assert_eq!(inventory["storage"][0]["access"], json!(["read"]));
    for component in [
        "unicode_lowercase",
        "word_count_report",
        "directory_bounded_read",
    ] {
        assert_ne!(has(&inventory, component), Some(false));
    }
    assert_ne!(has(&inventory, "utf8_word_stream"), Some(true));

    let key = OsStr::from_bytes(b"text-\xff");
    let grant = OsStr::from_bytes(b"--read=text-\xff");
    let file = data.path().join(key);
    let cases = [
        (
            "“B”\u{2003}A a ΟΣ ΟΣ\u{301}Α ΟΣ’ ΟΣ’Α İ \" \\\0 😀"
                .as_bytes()
                .to_vec(),
            grant,
            true,
            Ok(
                r#"[["\"",1],["\\\u0000",1],["a",2],["i̇",1],["ος",1],["ος’",1],["οσ́α",1],["οσ’α",1],["“b”",1],["😀",1]]"#,
            ),
        ),
        (vec![], grant, true, Ok("[]")),
        (
            "İ".repeat(33).into_bytes(),
            grant,
            true,
            Err("WordTooLong()"),
        ),
        (
            (0..129)
                .map(|i| format!("k{i} "))
                .collect::<String>()
                .into_bytes(),
            grant,
            true,
            Err("TooManyKeys()"),
        ),
        (
            [vec![b'a'; 65], b" \xf0\x90".to_vec()].concat(),
            grant,
            true,
            Err("Read(InvalidUtf8(byteOffset: 66))"),
        ),
        (
            vec![b'a'; 8_388_609],
            grant,
            true,
            Err("Read(LimitExceeded)"),
        ),
        (
            b"valid".to_vec(),
            OsStr::new("--read=text-�"),
            true,
            Err("Read(Denied)"),
        ),
        (
            b"valid".to_vec(),
            grant,
            false,
            Err("no provider bound for io.stdout"),
        ),
    ];
    let arguments = |command: &mut Command, read: &OsStr, stdout: bool| {
        command.arg("--args");
        if stdout {
            command.arg("--stdout");
        }
        command.arg(read).arg("--").arg(key);
    };
    let references = cases
        .iter()
        .map(|(bytes, read, stdout, expected)| {
            fs::write(&file, bytes).unwrap();
            let mut command = cli();
            command
                .arg("run")
                .arg(&app)
                .arg("--json")
                .arg(root_flag(data.path()));
            arguments(&mut command, read, *stdout);
            let output = run(&mut command, "");
            match expected {
                Ok(table) => {
                    let output = success(output);
                    assert_eq!(output, format!("{table}\n⟨result: Ok(())⟩\n"));
                    Ok(output)
                }
                Err(error) => {
                    let diagnostic = failure(&output);
                    assert_eq!(
                        diagnostic["message"],
                        if *stdout {
                            format!("entry returned Err({error})")
                        } else {
                            error.to_string()
                        }
                    );
                    Err(diagnostic)
                }
            }
        })
        .collect::<Vec<_>>();
    source.close().unwrap();
    assert_eq!(fs::read_dir(deploy.path()).unwrap().count(), 1);
    for ((bytes, read, stdout, _), reference) in cases.iter().zip(references) {
        fs::write(&file, bytes).unwrap();
        let mut command = deployed(&binary, &inventory, data.path(), isolated);
        arguments(&mut command, read, *stdout);
        let output = command.output().unwrap();
        match reference {
            Ok(expected) => assert_eq!(success(output), expected),
            Err(expected) => assert_eq!(failure(&output), expected),
        }
    }
}

fn ordered_apps(backend: &str, isolated: bool) {
    let source = tempfile::tempdir().unwrap();
    let deploy = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    if !require_directory(data.path(), true) {
        assert!(!isolated, "release gate requires a supported directory");
        return;
    }
    let word_source = source.path().join("word.tes");
    let store_source = source.path().join("store.tes");
    fs::write(&word_source, COUNTER).unwrap();
    fs::write(
        source.path().join("textFormats.tes"),
        include_str!("../examples/textFormats.tes"),
    )
    .unwrap();
    fs::write(&store_source, STORE).unwrap();
    let word = deploy.path().join("word");
    let store = deploy.path().join("store");
    let word_report = build(backend, &word_source, &word, None);
    let store_report = build(backend, &store_source, &store, None);
    assert_eq!(word_report["storage"][0]["access"], json!(["read"]));
    assert_eq!(
        store_report["storage"][0]["access"],
        json!(["read", "atomic_replace"])
    );
    assert_ne!(has(&word_report, "utf8_word_stream"), Some(false));
    assert_ne!(
        has(&word_report, "directory_atomic_replacement"),
        Some(true)
    );

    let native_key = OsStr::from_bytes(b"text-\xff");
    let read = OsStr::from_bytes(b"--read=text-\xff");
    let filename = data.path().join(native_key);
    let cases = [
        (
            "B!\u{2003}A b! ΟΣ ΟΣΑ ΟΣ’ ΟΣ’Α 😀".as_bytes().to_vec(),
            None,
        ),
        (b"\"\t\\\0\n".to_vec(), None),
        (b"".to_vec(), None),
        ("İ".repeat(33).into_bytes(), Some("WordTooLong")),
        (
            (0..129)
                .map(|i| format!("k{i} "))
                .collect::<String>()
                .into_bytes(),
            Some("TooManyKeys"),
        ),
        (
            [vec![b'a'; 65], b" \xf0\x90".to_vec()].concat(),
            Some("InvalidUtf8(byteOffset: 66)"),
        ),
    ];
    let references = cases
        .iter()
        .map(|(bytes, expected)| {
            fs::write(&filename, bytes).unwrap();
            let output = run(
                cli()
                    .arg("run")
                    .arg(&word_source)
                    .args(["--json", "--args", "--stdout"])
                    .arg(root_flag(data.path()))
                    .arg(read)
                    .arg("--")
                    .arg(native_key),
                "",
            );
            if let Some(expected) = expected {
                assert!(
                    failure(&output)["message"]
                        .as_str()
                        .unwrap()
                        .contains(expected)
                );
            } else {
                assert!(output.status.success(), "{output:?}");
            }
            output
        })
        .collect::<Vec<_>>();

    let store_file = data.path().join("store.json");
    let linked = Project::load(&store_source).unwrap().link().unwrap();
    let reference = linked.ordered_plan().unwrap().unwrap();
    let mut host = DirectoryProvider::open_root(data.path())
        .unwrap()
        .with_atomic_replacement()
        .unwrap();
    let grants = EffectGrants::default()
        .read("store.json")
        .write("store.json");
    let mut bindings = EffectBindings::new(&mut host, &grants, &grants, &grants);
    fs::write(&store_file, r#"{"x":"1"}"#).unwrap();
    let put = r#"["put","store.json","x","2"]"#;
    let get = r#"["get","store.json","x",""]"#;
    let expected_put = reference.run_entry(put, false, &mut bindings).unwrap().0;
    let expected_get = reference.run_entry(get, false, &mut bindings).unwrap().0;
    fs::write(&store_file, r#"{"x":"1"}"#).unwrap();
    source.close().unwrap();
    assert_eq!(fs::read_dir(deploy.path()).unwrap().count(), 2);

    let counter = || {
        let mut command = deployed(&word, &word_report, data.path(), isolated);
        command.args(["--args", "--stdout"]);
        command
    };
    for ((bytes, expected), reference) in cases.iter().zip(references) {
        fs::write(&filename, bytes).unwrap();
        let observed = counter()
            .arg(read)
            .arg("--")
            .arg(native_key)
            .output()
            .unwrap();
        assert_eq!(
            observed.status.code(),
            reference.status.code(),
            "{observed:?}"
        );
        assert_eq!(observed.stdout, reference.stdout);
        if expected.is_some() {
            assert_eq!(failure(&observed), failure(&reference));
        }
    }
    fs::write(&filename, b"valid").unwrap();
    let denied = counter()
        .arg("--read=text-�")
        .arg("--")
        .arg(native_key)
        .output()
        .unwrap();
    assert_eq!(
        failure(&denied)["message"],
        "entry returned Err(Read(Denied))"
    );
    std::os::unix::fs::symlink(&filename, data.path().join("alias")).unwrap();
    let alias = counter()
        .args(["--read=alias", "--", "alias"])
        .output()
        .unwrap();
    assert_eq!(
        failure(&alias)["message"],
        "entry returned Err(Read(Denied))"
    );
    let missing_stdout = deployed(&word, &word_report, data.path(), isolated)
        .arg("--args")
        .arg(read)
        .arg("--")
        .arg(native_key)
        .output()
        .unwrap();
    let missing_stdout = failure(&missing_stdout);
    assert_eq!(missing_stdout["class"], "missing_provider");
    assert_eq!(missing_stdout["operation"], "io.stdout");

    let open_store = |write| {
        let mut command = deployed(&store, &store_report, data.path(), isolated);
        command.arg("--read=store.json");
        if write {
            command.arg("--write=store.json");
        }
        command
    };
    let denied = run(&mut open_store(false), put);
    assert_eq!(
        failure(&denied)["message"],
        "entry returned Err(Replace(Denied))"
    );
    assert_eq!(fs::read_to_string(&store_file).unwrap(), r#"{"x":"1"}"#);
    assert_eq!(
        success(run(&mut open_store(true), put)),
        format!("{expected_put}\n")
    );
    assert_eq!(
        success(run(&mut open_store(false), get)),
        format!("{expected_get}\n")
    );

    for (invalid, reason) in [
        (r#"{"x":1}"#, "NonTextValue"),
        (r#"{"x":"1","x":"2"}"#, "duplicateKey"),
    ] {
        fs::write(&store_file, invalid).unwrap();
        let observed = failure(&run(&mut open_store(false), put));
        let expected = reference.run_entry(put, false, &mut bindings).unwrap_err();
        assert!(observed["message"].as_str().unwrap().contains(reason));
        assert_eq!(observed, serde_json::to_value(expected).unwrap());
        assert_eq!(fs::read_to_string(&store_file).unwrap(), invalid);
    }

    fs::write(&store_file, r#"{"x":"2"}"#).unwrap();
    let input = json!(["put", "store.json", "x", "a".repeat(2048)]).to_string();
    let mut limited = open_store(true);
    // Linux accepts a prefix up to this limit, then reports EFBIG on the
    // next write. Ignore SIGXFSZ so the binary handles the second result.
    unsafe {
        limited.pre_exec(|| {
            libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
            let limit = libc::rlimit {
                rlim_cur: 64,
                rlim_max: 64,
            };
            if libc::setrlimit(libc::RLIMIT_FSIZE, &limit) == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        });
    }
    assert_eq!(
        failure(&run(&mut limited, &input))["message"],
        "entry returned Err(Replace(Unavailable))"
    );
    assert_eq!(
        success(run(&mut open_store(false), get)),
        format!("{expected_get}\n")
    );
    assert_eq!(
        fs::read_dir(data.path()).unwrap().count(),
        3,
        "staging entry leaked"
    );
}

#[test]
fn package_ceiling_denies_native_replacement_even_with_operator_grant() {
    for backend in builds::backends() {
        package_ceiling_denial(backend, false);
    }
}

fn package_ceiling_denial(backend: &str, isolated: bool) {
    use rustix::fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags};
    use std::mem::MaybeUninit;

    let data = tempfile::tempdir().unwrap();
    if !require_directory(data.path(), true) {
        assert!(!isolated, "release gate requires a supported directory");
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let app = root.path().join("app");
    let worker = root.path().join("worker");
    for (package, manifest, path, body) in [
        (
            &app,
            "[package]\nname = 'app'\nversion = '0.1.0'\n[dependencies]\nworker = { path = '../worker' }\n[grants]\nwrites = ['data']\n",
            "main.tes",
            "use worker (store)\nmain(path: String) → Result Unit IOError ← store(path)\n",
        ),
        (
            &worker,
            "[package]\nname = 'worker'\nversion = '0.1.0'\n[grants]\nwrites = []\n",
            "lib.tes",
            "use std.fs (replaceFileAtomic)\npub store(path) ← replaceFileAtomic(path, encodeUtf8(\"changed\"))\n",
        ),
    ] {
        fs::create_dir_all(package.join("src")).unwrap();
        fs::write(package.join("tessera.toml"), manifest).unwrap();
        fs::write(package.join("src").join(path), body).unwrap();
    }
    let allowed = "[worker]\nuses = ['fs.write']\n";
    fs::write(app.join("tessera.permissions.toml"), allowed).unwrap();
    let deployment = tempfile::tempdir().unwrap();
    let binary = deployment.path().join("app");
    let report = build(backend, &app, &binary, None);
    root.close().unwrap();
    let file = data.path().join("data");
    fs::write(&file, b"original").unwrap();
    let events = inotify::init(CreateFlags::NONBLOCK | CreateFlags::CLOEXEC).unwrap();
    inotify::add_watch(
        &events,
        data.path(),
        WatchFlags::CREATE
            | WatchFlags::MODIFY
            | WatchFlags::ATTRIB
            | WatchFlags::DELETE
            | WatchFlags::MOVED_FROM
            | WatchFlags::MOVED_TO,
    )
    .unwrap();
    let mut buffer = [MaybeUninit::uninit(); 1024];
    let mut events = inotify::Reader::new(events, &mut buffer);
    let mut command = deployed(&binary, &report, data.path(), isolated);
    command.arg("--write=data");
    assert_eq!(
        failure(&run(&mut command, r#"["data"]"#))["message"],
        "entry returned Err(Denied)"
    );
    assert_eq!(fs::read(&file).unwrap(), b"original");
    assert_eq!(fs::read_dir(data.path()).unwrap().count(), 1);
    assert!(
        matches!(events.next(), Err(rustix::io::Errno::WOULDBLOCK)),
        "denial must precede even transient staging activity"
    );
    fs::write(data.path().join("control"), b"watch calibration").unwrap();
    assert!(events.next().unwrap().events().contains(ReadFlags::CREATE));
}

#[test]
fn deployed_streams_open_on_pull_and_close_after_short_prefix() {
    builds::backends()
        .into_iter()
        .for_each(streams_open_on_pull);
}

fn streams_open_on_pull(backend: &str) {
    let dir = tempfile::tempdir().unwrap();
    if !require_directory(dir.path(), false) {
        return;
    }
    let source = dir.path().join("pull.tes");
    fs::write(
        &source,
        include_str!("fixtures/native-deployment/file-pulls.tes"),
    )
    .unwrap();
    for (entry, expected) in [("zero", "⟨result: Ok([])⟩\n"), ("cancel", "⟨result: ()⟩\n")]
    {
        let bin = dir.path().join(entry);
        let report = build(backend, &source, &bin, Some(entry));
        let mut command = deployed(&bin, &report, dir.path(), false);
        assert_eq!(success(run(&mut command, r#"["missing"]"#)), expected);
    }
    let bin = dir.path().join("pull");
    let report = build(backend, &source, &bin, Some("main"));
    fs::write(dir.path().join("data"), b"A").unwrap();
    let mut command = deployed(&bin, &report, dir.path(), false);
    command.arg("--read=data");
    unsafe {
        command.pre_exec(|| {
            let limit = libc::rlimit {
                rlim_cur: 12,
                rlim_max: 12,
            };
            if libc::setrlimit(libc::RLIMIT_NOFILE, &limit) == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        });
    }
    let input = json!([vec!["data"; 64]]).to_string();
    assert_eq!(success(run(&mut command, &input)), "⟨result: Ok(64)⟩\n");
}

#[path = "support/builds.rs"]
mod builds;

use std::{
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
use tessera::modules::{EffectBindings, EffectGrants, Project, VirtualProvider};

fn example(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join(name)
}

fn launch(example: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
    command
        .arg("run")
        .arg(self::example(example))
        .args(["--args", "--stdout", "--json"])
        .stdin(Stdio::null());
    command
}

fn failure(output: &Output) -> serde_json::Value {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    serde_json::from_slice(&output.stderr).unwrap_or_else(|_| panic!("{output:?}"))
}

const COPY: &str = "std-file-to-text.tes";
const SUCCESS: &str = "Β β A\n⟨result: Ok(())⟩\n";

#[test]
fn file_to_text_keeps_filesystem_unbound_by_default() {
    let output = launch(COPY).args(["--", "data"]).output().unwrap();
    let error = failure(&output);
    assert_eq!(error["class"], "missing_provider");
    assert_eq!(error["operation"], "fs.read");

    let output = launch(COPY)
        .args(["--read=data", "--", "data"])
        .output()
        .unwrap();
    assert_eq!(
        failure(&output)["message"],
        "--read=NAME requires --fs-root=DIR"
    );
}

#[test]
fn file_to_text_runs_the_same_source_with_virtual_inputs_and_output() {
    let linked = Project::load(example(COPY)).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    for allowed in [true, false] {
        let mut grants = EffectGrants::default().args().stdout();
        if allowed {
            grants = grants.read("data");
        }
        let mut provider = VirtualProvider::default()
            .with_args(vec!["data".into()])
            .with_file("data", "Β β A");
        let result = plan.run(
            "",
            false,
            &mut EffectBindings::new(&mut provider, &grants, &grants, &grants),
        );
        let (summary, _) = result.unwrap();
        if allowed {
            assert_eq!(format!("{}{summary}\n", provider.stdout()), SUCCESS);
        } else {
            assert_eq!(summary, "⟨result: Err(Read(Denied))⟩");
            assert!(provider.stdout().is_empty());
        }
    }
}

#[cfg(target_os = "linux")]
fn host_root() -> Option<tempfile::TempDir> {
    use tessera::modules::DirectoryProvider;
    let root = tempfile::tempdir().unwrap();
    match DirectoryProvider::open_root(root.path()) {
        Ok(_) => Some(root),
        Err(error) if error.kind() == std::io::ErrorKind::Unsupported => {
            eprintln!("directory provider unavailable: {error}");
            None
        }
        Err(error) => panic!("{error}"),
    }
}

#[cfg(target_os = "linux")]
fn fs_root(root: &Path) -> std::ffi::OsString {
    let mut flag = std::ffi::OsString::from("--fs-root=");
    flag.push(root);
    flag
}

#[cfg(target_os = "linux")]
#[test]
fn file_to_text_grants_exact_native_names_and_keeps_open_confined() {
    use std::{ffi::OsStr, fs, io, os::unix::ffi::OsStrExt, os::unix::fs::symlink};
    let Some(root) = host_root() else { return };
    let native = OsStr::from_bytes(b"data-\xff");
    let grant = OsStr::from_bytes(b"--read=data-\xff");
    fs::write(root.path().join(native), "Β β A").unwrap();
    fs::write(root.path().join("data-�"), "different file").unwrap();
    symlink(native, root.path().join("alias")).unwrap();

    let with_root = || {
        let mut command = launch(COPY);
        command.arg(fs_root(root.path()));
        command
    };
    let success = with_root()
        .args([grant, OsStr::new("--"), native])
        .output()
        .unwrap();
    assert!(success.status.success(), "{success:?}");
    assert_eq!(success.stdout, SUCCESS.as_bytes());
    assert!(success.stderr.is_empty(), "{success:?}");

    let ungranted = with_root().args(["--", "data-�"]).output().unwrap();
    assert_eq!(
        failure(&ungranted)["message"],
        "entry returned Err(Read(Denied))"
    );

    for (path, read) in [
        (native, OsStr::new("--read=data-�")),
        (OsStr::new("alias"), OsStr::new("--read=alias")),
        (OsStr::new("../secret"), OsStr::new("--read=../secret")),
    ] {
        let denied = with_root()
            .args([read, OsStr::new("--"), path])
            .output()
            .unwrap();
        assert_eq!(
            failure(&denied)["message"],
            "entry returned Err(Read(Denied))"
        );
    }

    let (reader, writer) = io::pipe().unwrap();
    drop(reader);
    let broken = with_root()
        .args([grant, OsStr::new("--"), native])
        .stdout(Stdio::from(writer))
        .output()
        .unwrap();
    assert_eq!(
        failure(&broken)["message"],
        "entry returned Err(Write(BrokenPipe))"
    );

    fs::write(root.path().join(native), vec![b'a'; 65_537]).unwrap();
    let oversized = with_root()
        .args([grant, OsStr::new("--"), native])
        .output()
        .unwrap();
    assert_eq!(
        failure(&oversized)["message"],
        "entry returned Err(Read(LimitExceeded))"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn cli_can_bind_scoped_file_reads_and_stdin_together() {
    use std::{ffi::OsStr, fs, io::Write, os::unix::ffi::OsStrExt};
    let Some(root) = host_root() else { return };
    let files = root.path().join("files");
    fs::create_dir(&files).unwrap();
    let native = OsStr::from_bytes(b"data-\xff");
    fs::write(files.join(native), b"abc").unwrap();
    let program = root.path().join("main.tes");
    fs::write(
        &program,
        r#"use std.cli (args)
use std.fs
use std.io (readBytes)
use std.path (fromNative)

main() → Result ((Bytes, Bytes), Bytes) IOError ←
  argv ← args()?
  file ← fs.withFile(fromNative(argv[0]), ReadOnly, cursor ↦ chunks(cursor))?
  input ← readBytes(8)?
  Ok((file, input))

chunks(cursor) ←
  prefix ← fs.readUpTo(1, cursor)?
  suffix ← fs.readUpTo(2, cursor)?
  Ok((prefix, suffix))
"#,
    )
    .unwrap();
    let input = root.path().join("input.json");
    fs::File::create(&input).unwrap();
    let mut process = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("run")
        .arg(program)
        .arg(input)
        .arg(fs_root(&files))
        .arg(OsStr::from_bytes(b"--read=data-\xff"))
        .args(["--args", "--stdin", "--"])
        .arg(native)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    process.stdin.take().unwrap().write_all(b"\xff").unwrap();
    let output = process.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "⟨result: Ok((([97], [98, 99]), [255]))⟩\n"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn file_stream_cli_preserves_native_paths_and_requires_exact_read_grants() {
    use std::{ffi::OsStr, fs, os::unix::ffi::OsStrExt, os::unix::fs::symlink};

    let Some(root) = host_root() else { return };
    let files = root.path().join("files");
    fs::create_dir(&files).unwrap();
    let native = OsStr::from_bytes(b"data-\xff");
    let grant = OsStr::from_bytes(b"--read=data-\xff");
    fs::write(files.join(native), [255, 1, 2, 3, 4]).unwrap();
    fs::write(files.join("data-�"), b"other").unwrap();
    symlink(native, files.join("alias")).unwrap();

    let program = root.path().join("stream.tes");
    fs::write(
        &program,
        r#"use std.cli (args)
use std.fs (streamFile)
use std.path (fromNative)

main() → Result (Seq Bytes) IOError ←
  argv ← args()?
  fromNative(argv[0]) → streamFile(2) → takeUpTo(2)
"#,
    )
    .unwrap();
    let launch = |root: bool, grant: Option<&OsStr>, path: &OsStr| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_tessera"));
        cmd.arg("run")
            .arg(&program)
            .args(["--args", "--json"])
            .stdin(Stdio::null());
        if root {
            cmd.arg(fs_root(&files));
        }
        cmd.args(grant).arg("--").arg(path).output().unwrap()
    };
    let output = launch(true, Some(grant), native);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        output.stdout,
        "⟨result: Ok([[255, 1], [2, 3]])⟩\n".as_bytes()
    );
    assert!(output.stderr.is_empty(), "{output:?}");

    for (grant, path) in [
        (None, native),
        (Some(OsStr::new("--read=data-�")), native),
        (Some(OsStr::new("--read=alias")), OsStr::new("alias")),
    ] {
        let error = failure(&launch(true, grant, path));
        assert_eq!(error["operation"], "streamFile.acquire");
        assert!(
            error["message"].as_str().unwrap().contains("Denied"),
            "{error}"
        );
    }
    let error = failure(&launch(false, None, native));
    assert_eq!(error["class"], "missing_provider");
    assert_eq!(error["operation"], "fs.readFile");

    for backend in builds::backends() {
        let binary = root.path().join(backend);
        let build = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args(["build", "--backend", backend])
            .arg(&program)
            .arg("-o")
            .arg(&binary)
            .arg("--json")
            .output()
            .unwrap();
        if cfg!(all(
            target_arch = "x86_64",
            target_env = "gnu",
            target_pointer_width = "64"
        )) {
            assert!(build.status.success(), "{build:?}");
            for (grant, path) in [
                (Some(grant), native),
                (Some(OsStr::new("--read=data-�")), native),
                (Some(OsStr::new("--read=alias")), OsStr::new("alias")),
            ] {
                let interpreted = launch(true, grant, path);
                let compiled = Command::new(&binary)
                    .arg(fs_root(&files))
                    .args(["--args", "--json"])
                    .args(grant)
                    .arg("--")
                    .arg(path)
                    .output()
                    .unwrap();
                assert_eq!(compiled.status, interpreted.status);
                assert_eq!(compiled.stdout, interpreted.stdout);
                if !compiled.status.success() {
                    assert_eq!(failure(&compiled), failure(&interpreted));
                }
            }
        } else {
            assert_eq!(failure(&build)["class"], "unsupported_target");
        }
    }
}

const WORD_COUNT: &str = "std-word-count-cli.tes";
const WORD_STREAM: &str = "std-word-count-stream.tes";

fn word_count_cases() -> [(String, Result<String, &'static str>); 9] {
    let word = "Β".repeat(64);
    let keys = (0..128).map(|i| format!("k{i}")).collect::<Vec<_>>();
    let mut sorted = keys.clone();
    sorted.sort();
    let counts = sorted
        .iter()
        .map(|key| (key, if key == "k0" { 2 } else { 1 }))
        .collect::<Vec<_>>();
    [
        ("Β β A".into(), Ok(r#"[["a",1],["β",2]]"#.into())),
        (
            "B!\u{2003}A b! ΟΣ ΟΣΑ ΟΣ’ ΟΣ’Α 😀".into(),
            Ok(r#"[["a",1],["b!",2],["ος",1],["ος’",1],["οσα",1],["οσ’α",1],["😀",1]]"#.into()),
        ),
        ("".into(), Ok("[]".into())),
        (
            word.clone(),
            Ok(serde_json::to_string(&[(word.to_lowercase(), 1)]).unwrap()),
        ),
        ("β".repeat(65), Err("WordTooLong()")),
        ("İ".repeat(33), Err("WordTooLong()")),
        (format!("AΣ{}", "\u{0300}".repeat(65)), Err("WordTooLong()")),
        (
            format!("{} k0", keys.join(" ")),
            Ok(serde_json::to_string(&counts).unwrap()),
        ),
        (format!("{} overflow", keys.join(" ")), Err("TooManyKeys()")),
    ]
}

#[test]
fn word_count_virtual_handles_unicode_and_independent_limits() {
    for program in [WORD_COUNT, WORD_STREAM] {
        check_virtual_word_count(program);
    }
}

fn check_virtual_word_count(program: &str) {
    let linked = Project::load(example(program)).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().args().stdout().read("data");
    for (text, expected) in word_count_cases() {
        let mut world = VirtualProvider::default()
            .with_args(vec!["data".into()])
            .with_file("data", text);
        let (result, _) = plan
            .run(
                "",
                false,
                &mut EffectBindings::new(&mut world, &grants, &grants, &grants),
            )
            .unwrap();
        match expected {
            Ok(table) => {
                assert_eq!(world.stdout(), format!("{table}\n"));
                assert_eq!(result, "⟨result: Ok(())⟩");
            }
            Err(error) => {
                assert_eq!(world.stdout(), "");
                assert_eq!(result, format!("⟨result: Err({error})⟩"));
            }
        }
    }
    let denied = EffectGrants::default().args().stdout();
    let mut world = VirtualProvider::default()
        .with_args(vec!["data".into()])
        .with_file("data", "would otherwise succeed");
    let (result, _) = plan
        .run(
            "",
            false,
            &mut EffectBindings::new(&mut world, &denied, &grants, &grants),
        )
        .unwrap();
    assert_eq!(result, "⟨result: Err(Read(Denied))⟩");
    assert_eq!(world.stdout(), "");
    for (text, offset) in [(&b"a\xf0\x90"[..], 1), (&b"valid prefix \xff"[..], 13)] {
        let mut world = VirtualProvider::default()
            .with_args(vec!["data".into()])
            .with_file_bytes("data", text);
        let (result, _) = plan
            .run(
                "",
                false,
                &mut EffectBindings::new(&mut world, &grants, &grants, &grants),
            )
            .unwrap();
        assert_eq!(
            result,
            format!("⟨result: Err(Read(InvalidUtf8(byteOffset: {offset})))⟩")
        );
        assert!(world.stdout().is_empty());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn word_count_host_matches_virtual_cases_and_propagates_io_errors() {
    for program in [WORD_COUNT, WORD_STREAM] {
        check_host_word_count(program);
    }
}

#[cfg(target_os = "linux")]
fn check_host_word_count(program: &str) {
    use std::{ffi::OsStr, fs, io, os::unix::ffi::OsStrExt};
    let Some(root) = host_root() else { return };
    let native = OsStr::from_bytes(b"data-\xff");
    let path = root.path().join(native);
    fs::write(root.path().join("data-�"), b"other").unwrap();
    let with_root = |grant: bool| {
        let mut command = launch(program);
        command.arg(fs_root(root.path()));
        if grant {
            command.arg(OsStr::from_bytes(b"--read=data-\xff"));
        } else {
            command.arg("--read=data-�");
        }
        command.arg("--").arg(native);
        command
    };
    for (text, expected) in word_count_cases() {
        fs::write(&path, text).unwrap();
        let output = with_root(true).output().unwrap();
        match expected {
            Ok(table) => {
                assert!(output.status.success(), "{output:?}");
                assert!(output.stderr.is_empty(), "{output:?}");
                assert_eq!(
                    String::from_utf8(output.stdout).unwrap(),
                    format!("{table}\n⟨result: Ok(())⟩\n")
                );
            }
            Err(error) => {
                assert_eq!(
                    failure(&output)["message"],
                    format!("entry returned Err({error})")
                );
            }
        }
    }
    for (grant, error) in [(false, "Denied"), (true, "InvalidUtf8(byteOffset: 13)")] {
        fs::write(&path, b"valid prefix \xff").unwrap();
        let output = with_root(grant).output().unwrap();
        let diagnostic = failure(&output);
        assert_eq!(
            diagnostic["message"],
            format!("entry returned Err(Read({error}))")
        );
        if program == WORD_STREAM {
            let origins = diagnostic["related"].as_array().unwrap();
            let declaration = if grant { "text.tes" } else { WORD_STREAM };
            assert!(
                origins[0]["file"].as_str().unwrap().ends_with(declaration),
                "{diagnostic}"
            );
        }
    }

    fs::write(&path, "Β β A").unwrap();
    let (reader, writer) = io::pipe().unwrap();
    drop(reader);
    let output = with_root(true)
        .stdout(Stdio::from(writer))
        .output()
        .unwrap();
    assert_eq!(
        failure(&output)["message"],
        "entry returned Err(Write(BrokenPipe))"
    );
}

use std::{
    collections::VecDeque,
    io::{self, Read},
    num::NonZeroU64,
    sync::{Arc, Mutex},
};
use tessera::{
    modules::{
        DEFAULT_READ_LIMIT, EffectBindings, EffectGrants, EffectProvider, Project, StreamProvider,
        VirtualProvider,
    },
    observe::{
        CapturePolicy, Classification,
        Grant::Metadata,
        effects::{EffectTrace, Kind, Outcome},
    },
};

const FILE: &str = "tests/fixtures/bounded-read/file.tes";
const STDIN: &str = "tests/fixtures/bounded-read/stdin.tes";
const DEFAULT: &str = "tests/fixtures/bounded-read/default.tes";

#[cfg(unix)]
#[test]
fn native_path_bounded_reads_grant_and_access_only_the_exact_bytes() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    let linked = Project::load("tests/fixtures/bounded-read/native-path.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let name = OsString::from_vec(b"file\xff".to_vec());
    let mut provider = VirtualProvider::default()
        .with_args(vec![name.clone()])
        .with_native_file_bytes(&name, b"x\xce")
        .with_file("file�", "z");
    let args = EffectGrants::default().args();
    let read = args.clone().read_native(&name);
    let mut bindings = EffectBindings::new(&mut provider, &read, &read, &read);
    assert_eq!(
        plan.run("", false, &mut bindings).unwrap().0,
        "⟨result: Ok(⟨raw: Ok([120, 206]) ∥ strict: Err(InvalidUtf8(byteOffset: 1)) ∥ small: Err(LimitExceeded) ∥ displayKey: Err(Denied)⟩)⟩"
    );
    let display_only = args.read("file�");
    let mut bindings =
        EffectBindings::new(&mut provider, &display_only, &display_only, &display_only);
    assert_eq!(
        plan.run("", false, &mut bindings).unwrap().0,
        "⟨result: Ok(⟨raw: Err(Denied) ∥ strict: Err(Denied) ∥ small: Err(Denied) ∥ displayKey: Ok([122])⟩)⟩"
    );
}

#[test]
fn filesystem_limits_and_utf8_are_identical_in_virtual_and_directory_providers() {
    let linked = Project::load(FILE).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let fixture = tempfile::tempdir().unwrap();
    // Split λ between two physical chunks of the built-in providers.
    let text = format!("{}\r\nλ", "x".repeat(8190 - 1));
    let truncated = &text.as_bytes()[..text.len() - 1];
    let mut virtual_files = VirtualProvider::default()
        .with_file("good", &text)
        .with_file_bytes("truncated", truncated)
        .with_file_bytes("bad", b"a\xff")
        .with_file_bytes("early", b"\xffabcdef")
        .with_file_bytes("later", b"abc\xffdef")
        .with_file("empty", "");
    for name in ["good", "truncated", "bad", "early", "later", "empty"] {
        std::fs::write(
            fixture.path().join(name),
            virtual_files.file_bytes(name).unwrap(),
        )
        .unwrap();
    }
    let mut providers: Vec<&mut dyn EffectProvider> = vec![&mut virtual_files];
    let directory =
        tessera::modules::DirectoryProvider::new(std::fs::File::open(fixture.path()).unwrap());
    let mut directory = match directory {
        Ok(provider) => Some(provider),
        Err(error) if error.kind() == io::ErrorKind::Unsupported => {
            eprintln!("directory provider unavailable: {error}");
            None
        }
        Err(error) => panic!("directory provider setup: {error}"),
    };
    providers.extend(directory.iter_mut().map(|p| p as &mut dyn EffectProvider));
    let grants = EffectGrants::default()
        .read("good")
        .read("truncated")
        .read("empty")
        .read("bad")
        .read("early")
        .read("later");
    for provider in providers {
        let mut bindings = EffectBindings::new(provider, &grants, &grants, &grants);
        let mut run = |path: &str, limit: i64| {
            let args = format!(r#"["{path}", {limit}]"#);
            let output = plan.run(&args, false, &mut bindings).unwrap().0;
            assert_eq!(
                plan.reference(&args, false, &mut bindings).unwrap().0,
                output
            );
            output
        };
        assert!(run("good", text.len() as i64).contains(&format!("text: Ok({text:?})")));
        assert!(run("truncated", text.len() as i64).contains("InvalidUtf8(byteOffset: 8191)"));
        assert_eq!(
            run("bad", 3),
            "⟨bytes: Ok([97, 255]), text: Err(InvalidUtf8(byteOffset: 1))⟩"
        );
        // What is wrong within the limit is reported before the limit.
        assert_eq!(
            run("early", 3),
            "⟨bytes: Err(LimitExceeded), text: Err(InvalidUtf8(byteOffset: 0))⟩"
        );
        assert_eq!(
            run("later", 3),
            "⟨bytes: Err(LimitExceeded), text: Err(LimitExceeded)⟩"
        );
        assert_eq!(
            run("good", text.len() as i64 - 1),
            "⟨bytes: Err(LimitExceeded), text: Err(LimitExceeded)⟩"
        );
        assert_eq!(run("empty", 0), "⟨bytes: Ok([]), text: Ok(\"\")⟩");
        assert_eq!(
            run("empty", -1),
            "⟨bytes: Err(InvalidLimit), text: Err(InvalidLimit)⟩"
        );
    }
}

#[test]
fn omitted_limit_uses_the_published_quota() {
    let linked = Project::load(DEFAULT).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let mut provider =
        VirtualProvider::default().with_file_bytes("large", vec![b'x'; DEFAULT_READ_LIMIT + 1]);
    let grants = EffectGrants::default().read("large");
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    assert_eq!(
        plan.run(r#"["large"]"#, false, &mut bindings).unwrap().0,
        "⟨result: Err(LimitExceeded)⟩"
    );
}

#[test]
fn simulation_applies_limits_under_the_existing_file_model() {
    use tessera::simulation::{
        self, Budgets, Config, Operation, OperationOutcome, ProviderVersion, World,
    };
    let linked = Project::load(FILE).unwrap().link().unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let mut config = Config::new(
        0,
        Budgets {
            fuel: 100,
            events: 2,
            horizon: 0,
        },
    );
    config.providers.insert(ProviderVersion::TextFilesV1);
    config.files.insert("data".into(), "λ".into());
    let grants = EffectGrants::default().read("data");
    let mut world = World::new(config);
    let actual = world
        .run(&plan, r#"["data", 1]"#, false, &grants, &grants, &grants)
        .unwrap()
        .0;
    assert_eq!(
        actual,
        "⟨bytes: Err(LimitExceeded), text: Err(LimitExceeded)⟩"
    );
    let transitions = world.transitions();
    assert_eq!(transitions.len(), 2);
    for transition in transitions {
        assert_eq!(transition.operation, Operation::ReadText("data".into()));
        assert_eq!(
            transition.outcome,
            OperationOutcome::IoError(tessera::modules::IoError::LimitExceeded)
        );
    }
}

type ReadSteps = VecDeque<io::Result<&'static [u8]>>;

struct Script(Arc<Mutex<ReadSteps>>);

impl Read for Script {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let item = self
            .0
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected read")?;
        buffer[..item.len()].copy_from_slice(item);
        Ok(item.len())
    }
}

#[test]
fn stream_interrupt_short_read_eof_and_no_progress_are_distinct() {
    let linked = Project::load(STDIN).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().stdin();
    let run = |script: Vec<io::Result<&'static [u8]>>, limit| {
        let script = Arc::new(Mutex::new(VecDeque::from(script)));
        let mut provider = StreamProvider::<Vec<u8>>::new(None).with_stdin(Script(script.clone()));
        let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
        let result = plan.run(limit, false, &mut bindings).unwrap().0;
        assert!(script.lock().unwrap().is_empty());
        result
    };
    assert_eq!(
        run(
            vec![
                Err(io::ErrorKind::Interrupted.into()),
                Ok(b"\r\n\xce"),
                Ok(b"\xbb"),
                Ok(b"")
            ],
            "4"
        ),
        "⟨result: Ok(\"\\r\\nλ\")⟩"
    );
    assert_eq!(
        run(vec![Ok(b"\r\n\xce"), Ok(b"")], "8"),
        "⟨result: Err(InvalidUtf8(byteOffset: 2))⟩"
    );
    assert_eq!(
        run(vec![Err(io::ErrorKind::PermissionDenied.into())], "8"),
        "⟨result: Err(Denied)⟩"
    );
    assert_eq!(
        run(
            vec![Ok(b"\xce"), Err(io::ErrorKind::WouldBlock.into())],
            "8"
        ),
        "⟨result: Err(NoProgress)⟩"
    );
    assert_eq!(
        run(
            (0..16)
                .map(|_| Err(io::ErrorKind::Interrupted.into()))
                .collect(),
            "8"
        ),
        "⟨result: Err(Interrupted)⟩"
    );
}

#[test]
fn denied_stream_read_never_polls_the_reader() {
    let linked = Project::load(STDIN).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().stdin();
    let denied = EffectGrants::default();
    // Even one attempted read panics.
    let mut provider = StreamProvider::<Vec<u8>>::new(None).with_stdin(Script(Arc::default()));
    let mut trace = EffectTrace::new(
        CapturePolicy::new(Metadata, Metadata, Metadata, Metadata),
        Classification::Public,
        16,
        NonZeroU64::MIN,
    )
    .unwrap();
    let mut bindings =
        EffectBindings::new(&mut provider, &grants, &grants, &denied).with_trace(&mut trace);
    assert_eq!(
        plan.run("4", false, &mut bindings).unwrap().0,
        "⟨result: Err(Denied)⟩"
    );
    let records: Vec<_> = trace.pending().map(|record| record.kind).collect();
    assert!(matches!(
        records.as_slice(),
        [
            Kind::Call(_),
            Kind::Returned {
                outcome: Outcome::Denied,
                ..
            }
        ]
    ));
}

#[test]
fn byte_stream_consumes_only_one_extra_byte_when_probing_the_limit() {
    let linked = Project::load("tests/fixtures/bounded-read/stdin-bytes.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().stdin();
    let mut provider = VirtualProvider::default().with_stdin([0, 255, 7, 8, 9]);
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    assert_eq!(
        plan.run("2", false, &mut bindings).unwrap().0,
        "⟨first: Err(LimitExceeded), second: Ok([8, 9])⟩"
    );
}

#[test]
fn launcher_binds_stdin_separately_from_program_arguments() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let input = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(input.path(), "4").unwrap();
    let exe = env!("CARGO_BIN_EXE_tessera");
    let child = || Command::new(exe);
    let mut run = child()
        .args(["run", STDIN])
        .arg(input.path())
        .arg("--stdin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    run.stdin
        .take()
        .unwrap()
        .write_all(b"\xce\xbb\r\n")
        .unwrap();
    let result = run.wait_with_output().unwrap();
    assert!(result.status.success(), "{:?}", result.stderr);
    assert!(
        String::from_utf8(result.stdout)
            .unwrap()
            .contains("Ok(\"λ\\r\\n\")")
    );
    for input in [&["-"][..], &[]] {
        let result = child()
            .args(["run", STDIN])
            .args(input)
            .arg("--stdin")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert_eq!(
            String::from_utf8(result.stderr).unwrap(),
            "--stdin gives standard input to the program, so its arguments need a file as INPUT\n"
        );
        assert!(result.stdout.is_empty());
    }
}

/// Nothing else reads stdin then, so all of it is for the program.
#[test]
fn stdin_needs_no_input_file_if_the_program_has_no_parameters() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("tool.tes");
    std::fs::write(
        &source,
        "use std.io (readText, readBytes)\nmain() : () → (Result String IOError, Result Bytes IOError) ←\n  text ← readText(2)\n  (text, readBytes(9))\n",
    )
    .unwrap();
    let file = dir.path().join("input");
    std::fs::write(&file, "").unwrap();
    for command in ["run", "inspect"] {
        for input in [None, Some("-"), Some(file.to_str().unwrap())] {
            let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
                .arg(command)
                .arg(&source)
                .args(input)
                .arg("--stdin")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(b"abcde").unwrap();
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success(), "{command} {input:?}: {output:?}");
            let shown = String::from_utf8(output.stdout).unwrap();
            let expected = "(Err(LimitExceeded), Ok([100, 101]))";
            assert!(shown.contains(expected), "{command} {input:?}: {shown}");
        }
    }
}

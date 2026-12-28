#![cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]

use loopback::address;
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    os::{fd::AsRawFd, unix::process::ExitStatusExt},
    path::Path,
    process::{Child, ChildStdout, Command, Output, Stdio},
    time::{Duration, Instant},
};
use tessera::modules::{
    EffectBindings, EffectGrants, Linked, LoopbackTransport, Project, StreamProvider, Timestamp,
    VirtualClock, VirtualProvider,
};
use tessera::random::{Distribution, Key, Label};

#[path = "support/builds.rs"]
mod builds;
#[path = "support/clean_cpu.rs"]
mod clean_cpu;
#[path = "support/loopback.rs"]
mod loopback;

fn build(backend: &str, source: &Path, binary: &Path) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["build", "--backend", backend])
        .arg(source)
        .arg("-o")
        .arg(binary)
        .args(["--dependency-inventory", "--json"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn deployed(binary: &Path) -> Command {
    let mut command = Command::new(binary);
    command
        .current_dir(binary.parent().unwrap())
        .env_clear()
        .env("PATH", "");
    command
}

fn reference(source: &Linked) -> (Result<String, tessera::ExecutionFailure>, String) {
    let grants = EffectGrants::default().stdout().monotonic_clock().timer();
    let mut provider =
        VirtualProvider::default().with_clock(VirtualClock::new(Timestamp::from_unix_nanos(0)));
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    let result = source
        .scalar_plan()
        .unwrap()
        .reference("", false, &mut bindings)
        .map(|(output, _)| output);
    (result, provider.stdout().to_owned())
}

fn assert_native_eq(output: Output, expected: String) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
    assert!(output.stderr.is_empty());
}

#[test]
fn scoped_file_and_structured_tasks_fail_before_codegen() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("scoped.tes");
    let binary = root.path().join("app");
    fs::write(
        &source,
        concat!(
            "use std.fs as fs\n",
            "use std.task as task\n",
            "read(path) : String → Result Bytes IOError ←\n",
            "  fs.withFile(path, ReadOnly, file ↦ fs.readUpTo(1, file))\n",
            "main(path) : String → Result (Int, Bytes) IOError ←\n",
            "  pair ← task.both(unit ↦ 1, unit ↦ 2, [])\n",
            "  bytes ← read(path)?\n",
            "  Ok((pair.0 + pair.1, bytes))\n",
        ),
    )
    .unwrap();
    let linked = Project::load(&source).unwrap().link().unwrap();
    let Err(failure) = linked.scalar_plan().unwrap().cpu_artifact() else {
        panic!("a scoped file loan must not reach structured Rust code generation");
    };
    let actual = serde_json::to_value(failure).unwrap();
    assert_eq!(actual["class"], "unsupported_target");
    assert_eq!(actual["target"], "cpu");
    assert_eq!(actual["operation"], "withFile");
    assert_eq!(actual["declaration"]["line"], 4);
    assert_eq!(actual["call"]["line"], 7);
    assert!(
        actual["message"]
            .as_str()
            .unwrap()
            .contains("structured runtime")
    );

    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["build", "--backend", "rust"])
        .arg(&source)
        .arg("-o")
        .arg(&binary)
        .args(["--dependency-inventory", "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(!binary.exists());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stderr).unwrap(),
        actual
    );
}

#[test]
fn native_nested_groups_reuse_slots_and_preserve_input_order() {
    let deploy = tempfile::tempdir().unwrap();
    let source = Path::new("tests/fixtures/tasks/concurrent-pair.tes");
    let binaries = builds::backends().into_iter().map(|backend| {
        let binary = deploy.path().join(backend);
        build(backend, source, &binary);
        binary
    });
    let binaries: Vec<_> = binaries.collect();
    let linked = Project::load(source).unwrap().link().unwrap();
    let plan = linked.scalar_plan().unwrap();
    let grants = EffectGrants::default();
    let mut provider = VirtualProvider::default();
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    for count in [0, 3, 300] {
        let input = json!([(0..count).collect::<Vec<_>>()]).to_string();
        let expected = plan.reference(&input, false, &mut bindings).unwrap().0;
        for binary in &binaries {
            let mut child = deployed(binary)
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
            assert_native_eq(child.wait_with_output().unwrap(), format!("{expected}\n"));
        }
    }
}

#[test]
fn isolated_tasks_preserve_backpressure_effect_order_and_checked_failure() {
    let deploy = tempfile::tempdir().unwrap();
    for (fixture, expected) in [
        (
            "native-backpressure",
            Some(concat!(
                "send A\nsend B\nclose intake\nsender resumed\n",
                "⟨result: ⟨first: Some(\"A\") ∥ end: None ∥ done: Some(Err(\"B\"))⟩⟩\n",
            )),
        ),
        ("native-invalid-capacity", None),
        ("native-contract", None),
    ] {
        let source = tempfile::tempdir().unwrap();
        let path = source.path().join("main.tes");
        fs::copy(format!("tests/fixtures/tasks/{fixture}.tes"), &path).unwrap();
        let linked = Project::load(&path).unwrap().link().unwrap();
        let binaries = builds::backends().into_iter().map(|backend| {
            let binary = deploy.path().join(format!("{backend}-{fixture}"));
            let inventory = build(backend, &path, &binary);
            if backend == "rust" {
                let components = inventory["runtime_components"].as_array().unwrap();
                assert!(components.contains(&json!("structured_tasks")));
            }
            binary
        });
        let binaries: Vec<_> = binaries.collect();
        drop(source);
        let (result, effects) = reference(&linked);
        for binary in &binaries {
            let output = deployed(binary)
                .args(["--stdout", "--json"])
                .output()
                .unwrap();
            if let Some(expected) = expected {
                let result = result.as_ref().unwrap();
                assert_eq!(format!("{effects}{result}\n"), expected);
                assert_native_eq(output, expected.into());
            } else {
                let failure = result.as_ref().unwrap_err();
                assert!(effects.is_empty());
                assert!(!output.status.success());
                assert!(output.stdout.is_empty());
                let actual: Value = serde_json::from_slice(&output.stderr).unwrap();
                let expected = serde_json::to_value(failure).unwrap();
                for key in ["class", "operation", "message", "declaration", "call"] {
                    assert_eq!(actual[key], expected[key], "{key}");
                }
            }
        }
    }
}

/// Build one entry and run it on each input, next to the interpreter.
fn against_reference(source: &str, entry: &str, inputs: &[Value]) -> Vec<(bool, String)> {
    let dir = tempfile::tempdir().unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join(source);
    let file = dir.path().join("input");
    let tessera = || Command::new(env!("CARGO_BIN_EXE_tessera"));
    let binaries = builds::backends().into_iter().map(|backend| {
        let binary = dir.path().join(backend);
        let mut command = tessera();
        command
            .args(["build", "--backend", backend])
            .arg(&source)
            .args(["--only", entry]);
        let built = command.arg("-o").arg(&binary).output().unwrap();
        assert!(built.status.success(), "{built:?}");
        (backend, binary)
    });
    let binaries: Vec<_> = binaries.collect();
    let observe = |command: &mut Command| {
        let output = command.args(["--stdout", "--json"]).output().unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        let failure = (!output.status.success()).then(|| {
            let failure: Value = serde_json::from_slice(&output.stderr).unwrap();
            const KEYS: [&str; 6] = [
                "class",
                "operation",
                "message",
                "declaration",
                "call",
                "cleanup",
            ];
            KEYS.map(|key| failure[key].clone())
        });
        (stdout, failure)
    };
    let run = |input: &Value| {
        fs::write(&file, input.to_string()).unwrap();
        let mut reference = tessera();
        reference.arg("run").arg(&source).arg(&file);
        let expected = observe(reference.args(["--only", entry]));
        for (backend, binary) in &binaries {
            let actual = observe(deployed(binary).stdin(fs::File::open(&file).unwrap()));
            assert_eq!(actual, expected, "{backend} {entry} {input}");
        }
        (expected.1.is_none(), expected.0)
    };
    inputs.iter().map(run).collect()
}

/// Generated code checks for cancellation only after steps that can cause it.
/// Moving the cancel over every turn of a child whose group fails covers the
/// one case that no operation reports by itself. The owner of that child is
/// the program in `main` and a spawned task in `spawned`; `stopped` cancels a
/// task from outside, between the steps that print.
#[test]
fn a_cancelled_task_stops_at_the_same_step_as_the_reference() {
    let inputs: Vec<_> = (0..5).map(|turns| json!([vec![0; turns], 1])).collect();
    let outputs = |entry| {
        against_reference(
            "tests/fixtures/tasks/native-cancel-point.tes",
            entry,
            &inputs,
        )
    };
    // Cancelled before the group fails, just after, and too late.
    let [before, after] = ["cancel\ncontinued 1\n", "cancel\n"];
    let owner = [before, before, after, "", ""].map(|text| (false, text.to_owned()));
    assert_eq!(outputs("main"), owner);
    assert_eq!(outputs("spawned"), owner);
    let none = "cancel\n⟨result: None⟩\n";
    let stopped = [
        (true, none.to_owned()),
        (true, format!("first 1\n{none}")),
        (true, format!("first 1\nsecond 0\n{none}")),
        (false, "first 1\nsecond 0\n".to_owned()),
        (false, "first 1\nsecond 0\n".to_owned()),
    ];
    assert_eq!(outputs("stopped"), stopped);
}

/// `tests/tasks.rs` spells out what the interpreter does.
#[test]
fn an_err_that_a_callback_returns_cancels_nothing() {
    let source = "tests/fixtures/tasks/native-groups.tes";
    let outputs = against_reference(source, "errs", &[json!(2)]);
    assert!(outputs[0].0, "{outputs:?}");
}

/// `tests/tasks.rs` spells out what the interpreter does.
#[test]
fn stopped_groups_agree_with_the_reference() {
    let source = "tests/fixtures/tasks/native-groups.tes";
    let leaves = against_reference(source, "leaves", &[0, 1, 2].map(|mode| json!(mode)));
    assert_eq!(leaves[..2], [(); 2].map(|()| (false, "owner\n".to_owned())));
    let failures = against_reference(source, "failures", &[json!(1), json!(3)]);
    assert_eq!([failures[0].0, failures[1].0], [false, true]);
    let turns: Vec<_> = (0..7).map(|turns| json!([vec![0; turns]])).collect();
    against_reference(source, "halts", &turns);
}

/// Tasks that go on from one version of a list share its storage. The lengths
/// cover storage with and without room. The interpreter shares the code that
/// this tests, so the lists are spelled out.
#[test]
fn growing_lists_stay_apart_between_tasks() {
    let list = |n: usize, more: &[&str]| {
        let mut items = vec!["\"0\"".to_owned(); n];
        items.extend(more.iter().map(|item| format!("{item:?}")));
        format!("[{}]", items.join(", "))
    };
    let extended = |n, a, b, c| {
        let lists = [list(n, &[]), list(n, &[a]), list(n, &[a, b, c])];
        format!("Some(({}))", lists.join(", "))
    };
    let inputs: Vec<_> = (0..9).map(|n| json!([vec![0; n]])).collect();
    let check = |entry, expected: &dyn Fn(usize) -> Vec<String>| {
        let source = "tests/fixtures/tasks/native-growing.tes";
        let outputs = against_reference(source, entry, &inputs);
        for (n, output) in outputs.into_iter().enumerate() {
            let expected = format!("⟨result: ({})⟩\n", expected(n).join(", "));
            assert_eq!(output, (true, expected), "{entry} {n}");
        }
    };
    check("captured", &|n| {
        vec![
            list(n, &[]),
            list(n, &["o1", "o2"]),
            extended(n, "x1", "x2", "x3"),
            extended(n, "y1", "y2", "y3"),
        ]
    });
    check("sent", &|n| {
        let refused = list(n, &["s1", "s2"]);
        vec![
            list(n, &[]),
            list(n, &["r1", "r3"]),
            list(n, &["s1"]),
            list(n, &["s1", "r2"]),
            format!(
                "Some(({}, (Ok(()), Ok(()), Err({refused}))))",
                list(n, &["s1", "s2", "s3"])
            ),
        ]
    });
    check("cancelled", &|n| {
        vec![
            list(n, &[]),
            list(n, &["o1"]),
            "None".to_owned(),
            extended(n, "y1", "y2", "y3"),
        ]
    });
}

// A separate trusted test launcher replaces only the local clock. The generated
// application, bindings, futures and scheduler are the production ones.
#[test]
fn compiled_deadline_ties_and_cancellation_match_reference() {
    let dir = tempfile::tempdir().unwrap();
    let linked = Project::load(Path::new("tests/fixtures/tasks/native-deadline.tes"))
        .unwrap()
        .link()
        .unwrap();
    let artifact = linked.scalar_plan().unwrap().cpu_artifact().unwrap();
    let source = dir.path().join("test.rs");
    let binary = dir.path().join("test");
    let modified = artifact.rust.replace("mod modules {\n", r#"mod modules {
#[derive(Default)]
struct ExactClock {
    domain: crate::time_values::ClockDomain,
    now: i64,
}
impl ExactClock {
    fn monotonic_now(&mut self) -> Result<crate::time_values::Instant, crate::NativeFailure> {
        Ok(self.domain.instant(self.now))
    }
    fn sleep_until(&mut self, deadline: &crate::time_values::Instant) -> Result<(), crate::NativeFailure> {
        self.now = self.now.max(self.domain.ticks(deadline)?);
        Ok(())
    }
}
"#).replace("clock: SystemClock", "clock: ExactClock");
    fs::write(&source, modified).unwrap();
    let compiled = Command::new("rustc")
        .args(["--edition", "2024", "-O"])
        .arg(&source)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    fs::remove_file(source).unwrap();
    let (result, effects) = reference(&linked);
    let expected = concat!(
        "handoff\n",
        "⟨result: ⟨hit: ⟨value: Some(17) ∥ timedOut: false ∥ tied: true⟩ ∥ timedOut: true ∥ tied: false ∥ group: None⟩⟩\n"
    );
    assert_eq!(format!("{effects}{}\n", result.unwrap()), expected);
    assert_native_eq(
        deployed(&binary)
            .args(["--stdout", "--timer", "--clock-monotonic"])
            .output()
            .unwrap(),
        expected.into(),
    );
}

fn request(endpoint: SocketAddr, data: &str) -> Vec<u8> {
    let stop = Instant::now() + Duration::from_secs(3);
    let mut stream = loop {
        match TcpStream::connect(endpoint) {
            Ok(stream) => break stream,
            Err(error) => {
                assert!(Instant::now() < stop, "could not connect: {error}");
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    stream.write_all(data.as_bytes()).unwrap();
    stream.shutdown(Shutdown::Write).unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).unwrap();
    response
}

fn blocked_stdout(command: &mut Command) -> (io::PipeReader, u64) {
    let (reader, mut writer) = io::pipe().unwrap();
    // A full pipe keeps the launcher alive at its result write. A client
    // seeing EOF before the pipe drains therefore tests task cleanup.
    let capacity = unsafe { libc::fcntl(writer.as_raw_fd(), libc::F_GETPIPE_SZ) };
    assert!(capacity > 0);
    writer.write_all(&vec![0; capacity as usize]).unwrap();
    command.stdout(writer);
    (reader, capacity as u64)
}

struct WorkerChild(Option<Child>);

impl Drop for WorkerChild {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[test]
fn deployed_http_worker_matches_reference() {
    for backend in builds::backends() {
        http_worker(backend, false);
    }
}

#[test]
#[ignore = "release gate: requires bubblewrap and unprivileged namespaces"]
fn deployed_http_worker_in_clean_cpu_namespace() {
    const PARENT_NS: &str = "TESSERA_HTTP_TEST_PARENT_NETNS";
    let current = fs::read_link("/proc/self/ns/net").unwrap();
    if let Some(parent) = std::env::var_os(PARENT_NS) {
        assert_ne!(
            current.as_os_str(),
            parent,
            "worker peer must leave the host network"
        );
    } else {
        // The test peer keeps its build tools and /dev/null. The worker
        // shares the private loopback but gets its own restricted mounts.
        let output = Command::new("bwrap")
            .args([
                "--unshare-user",
                "--unshare-net",
                "--die-with-parent",
                "--bind",
                "/",
                "/",
                "--dev",
                "/dev",
                "--",
            ])
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "deployed_http_worker_in_clean_cpu_namespace",
                "--ignored",
                "--nocapture",
            ])
            .env(PARENT_NS, current)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    http_worker("rust", true);
    http_digest("rust", true);
}

#[test]
fn deployed_http_digest_links_network_hash_and_seeded_random() {
    for backend in builds::backends() {
        http_digest(backend, false);
    }
}

fn http_digest(backend: &str, isolated: bool) {
    let source = tempfile::tempdir().unwrap();
    let path = source.path().join("main.tes");
    fs::write(&path, include_str!("fixtures/tasks/native-http-digest.tes")).unwrap();
    let deploy = tempfile::tempdir().unwrap();
    let binary = deploy.path().join("digest");
    let inventory = build(backend, &path, &binary);
    source.close().unwrap();
    if backend == "rust" {
        let components = inventory["runtime_components"].as_array().unwrap();
        for component in ["loopback_network", "sha256", "seeded_random"] {
            assert!(components.contains(&json!(component)), "{inventory}");
        }
    }
    assert_eq!(inventory["network"]["binding"], "--network");
    assert_eq!(inventory["storage"], json!([]));
    assert_eq!(inventory["external_services"], json!([]));
    assert_eq!(fs::read_dir(deploy.path()).unwrap().count(), 1);

    let listen = address();
    let key = Key::new(u64::MAX).derive(Label::Int(-7));
    let expected = 200
        + key
            .derive(Label::Text("reply".into()))
            .prepare(Distribution::UniformI64 { lower: 0, upper: 4 })
            .unwrap()
            .at(0)
            .unwrap();
    let mut command = if isolated {
        clean_cpu::command_with_loopback_peer(&binary, &inventory)
    } else {
        deployed(&binary)
    };
    let child = command
        .arg("--network")
        .arg(format!("--net-listen={listen}"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut child = WorkerChild(Some(child));
    serde_json::to_writer(
        child.0.as_mut().unwrap().stdin.take().unwrap(),
        &json!([listen.to_string(), key]),
    )
    .unwrap();
    let reply = request(
        listen,
        "POST /digest HTTP/1.1\r\nHost: local\r\nContent-Length: 3\r\n\r\nabc",
    );
    assert_native_eq(
        child.0.take().unwrap().wait_with_output().unwrap(),
        format!("⟨result: Ok({expected})⟩\n"),
    );
    assert!(reply.starts_with(format!("HTTP/1.1 {expected} ").as_bytes()));
    assert!(
        reply
            .ends_with(b"\r\n\r\nba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    );
    drop(TcpListener::bind(listen).expect("digest worker must release its listener"));
}

fn network_program(binary: &Path, listen: SocketAddr) -> (WorkerChild, BufReader<ChildStdout>) {
    start_network_program(&mut deployed(binary), listen)
}

fn start_network_program(
    command: &mut Command,
    listen: SocketAddr,
) -> (WorkerChild, BufReader<ChildStdout>) {
    let mut child = command
        .args(["--stdout", "--clock-monotonic", "--timer", "--network"])
        .arg(format!("--net-listen={listen}"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    write!(child.stdin.take().unwrap(), "[\"{listen}\"]").unwrap();
    let stdout = BufReader::new(child.stdout.take().unwrap());
    (WorkerChild(Some(child)), stdout)
}

fn wait_for(stdout: &mut impl BufRead, line: &str) {
    let mut lines = stdout.lines().map(Result::unwrap);
    assert!(lines.any(|next| next == line), "no {line:?}");
}

/// Send SIGTERM while the program waits. It must not wait for its timeout.
fn end_wait((mut child, mut stdout): (WorkerChild, BufReader<ChildStdout>)) {
    std::thread::sleep(Duration::from_millis(50)); // It waits after printing.
    let start = Instant::now();
    let child = child.0.as_mut().unwrap();
    let pid = child.id().try_into().unwrap();
    assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
    let mut rest = String::new();
    stdout.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "released\n");
    assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGTERM));
    assert!(start.elapsed() < Duration::from_secs(1));
}

/// The deadline that cancels the request does not reach its release. SIGTERM
/// then ends a wait for a connection, or for a request.
#[test]
fn a_release_replies_after_the_deadline_of_its_group() {
    for backend in builds::backends() {
        replies_after_a_deadline(backend);
    }
}

fn replies_after_a_deadline(backend: &str) {
    let deploy = tempfile::tempdir().unwrap();
    let binary = deploy.path().join("bracket");
    let source = Path::new("tests/fixtures/network/task-bracket.tes");
    build(backend, source, &binary);
    let listen = address();
    let (child, mut stdout) = network_program(&binary, listen);
    let reply = request(
        listen,
        "POST / HTTP/1.1\r\nHost: local\r\nContent-Length: 2\r\n\r\nhi",
    );
    let reply = String::from_utf8(reply).unwrap();
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    assert!(reply.ends_with("\r\n\r\nhi"), "{reply}");
    wait_for(&mut stdout, "timed out true");
    wait_for(&mut stdout, "accept");
    end_wait((child, stdout));

    let listen = address();
    let (child, mut stdout) = network_program(&binary, listen);
    wait_for(&mut stdout, "accept");
    let silent = TcpStream::connect(listen).unwrap();
    wait_for(&mut stdout, "receive");
    end_wait((child, stdout));
    drop(silent);
}

/// SIGTERM comes while the server works on a request, when another one has just
/// accepted a connection, and while a third one waits for a connection.
#[test]
fn a_server_replies_before_it_stops() {
    let deploy = tempfile::tempdir().unwrap();
    for backend in builds::backends() {
        let binary = deploy.path().join(backend);
        build(backend, Path::new(SERVER), &binary);
        replies_before_it_stops(&binary);
    }
}

const SERVER: &str = "tests/fixtures/network/task-serve.tes";

fn replies_before_it_stops(binary: &Path) {
    let deploy = tempfile::tempdir().unwrap();
    let stop = |child: &WorkerChild| {
        let pid = child.0.as_ref().unwrap().id().try_into().unwrap();
        assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
    };
    let end = |mut child: WorkerChild, mut stdout: BufReader<ChildStdout>, expected: &str| {
        let mut rest = String::new();
        stdout.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, expected);
        assert!(child.0.as_mut().unwrap().wait().unwrap().success());
    };

    let listen = address();
    let (child, mut stdout) = network_program(binary, listen);
    wait_for(&mut stdout, "accept");
    let post = "POST / HTTP/1.1\r\nHost: local\r\nContent-Length: 2\r\n\r\nhi";
    let client = std::thread::spawn(move || String::from_utf8(request(listen, post)).unwrap());
    wait_for(&mut stdout, "work");
    stop(&child);
    let reply = client.join().unwrap();
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    assert!(reply.ends_with("\r\n\r\nhi"), "{reply}");
    end(child, stdout, "replied true\nstopped\n⟨result: Ok(1)⟩\n");

    let library = deploy.path().join("stop-after-accept.so");
    let output = Command::new("cc")
        .args(["-shared", "-fPIC", "-o"])
        .arg(&library)
        .arg("tests/fixtures/network/stop-after-accept.c")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let listen = address();
    let (child, stdout) =
        start_network_program(deployed(binary).env("LD_PRELOAD", &library), listen);
    let reply = String::from_utf8(request(listen, post)).unwrap();
    assert!(reply.ends_with("\r\n\r\nhi"), "{reply}");
    end(
        child,
        stdout,
        "accept\nwork\nreplied true\nstopped\n⟨result: Ok(1)⟩\n",
    );

    let (child, mut stdout) = network_program(binary, address());
    wait_for(&mut stdout, "accept");
    std::thread::sleep(Duration::from_millis(50)); // Now it waits.
    let start = Instant::now();
    stop(&child);
    end(child, stdout, "stopped\n⟨result: Ok(1)⟩\n");
    assert!(start.elapsed() < Duration::from_secs(1));
}

fn http_worker(backend: &str, isolated: bool) {
    let sources = tempfile::tempdir().unwrap();
    let src = sources.path().join("worker.tes");
    for file in ["worker.tes", "service.tes"] {
        fs::copy(
            Path::new("examples/packages/http-service/src").join(file),
            sources.path().join(file),
        )
        .unwrap();
    }
    let linked = Project::load(&src).unwrap().link().unwrap();
    let deploy = tempfile::tempdir().unwrap();
    let binary = deploy.path().join("worker");
    let inventory = build(backend, &src, &binary);
    if backend == "rust" {
        let components = inventory["runtime_components"].as_array().unwrap();
        assert!(components.contains(&json!("loopback_network")));
        for component in ["sha256", "seeded_random"] {
            assert!(!components.contains(&json!(component)));
        }
    }
    sources.close().unwrap();
    let command = || {
        if isolated {
            clean_cpu::command_with_loopback_peer(&binary, &inventory)
        } else {
            deployed(&binary)
        }
    };
    let flags = ["--clock-monotonic", "--timer", "--json"];
    let missing = command().args(flags).output().unwrap();
    assert!(!missing.status.success());
    assert!(missing.stdout.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&missing.stderr).unwrap()["class"],
        "missing_provider"
    );
    let listen = address();
    let wrong_grant = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut denied = command();
    let mut child = WorkerChild(Some(
        denied
            .args(flags)
            .arg("--network")
            .arg(format!(
                "--net-listen={}",
                wrong_grant.local_addr().unwrap()
            ))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    ));
    child
        .0
        .as_mut()
        .unwrap()
        .stdin
        .take()
        .unwrap()
        .write_all(format!("[\"{listen}\",500000000,0]").as_bytes())
        .unwrap();
    let denied = child.0.take().unwrap().wait_with_output().unwrap();
    assert!(!denied.status.success());
    assert!(denied.stdout.is_empty());
    let failure: Value = serde_json::from_slice(&denied.stderr).unwrap();
    assert_eq!(failure["class"], "host_operation", "{failure}");
    assert!(
        failure["message"].as_str().unwrap().contains("Denied"),
        "{failure}"
    );
    drop(TcpListener::bind(listen).expect("denied worker must not retain a listener"));
    drop(wrong_grant);

    for (data, delay, expected) in [
        (
            "POST /work HTTP/1.1\r\nHost: local\r\nContent-Length: 2\r\n\r\n[]",
            0,
            "Ok(Some(200))",
        ),
        (
            "POST /work HTTP/1.1\r\nHost: local\r\nContent-Length: 3\r\n\r\n[",
            0,
            "Err(Protocol)",
        ),
        (
            "POST /work HTTP/1.1\r\nHost: local\r\nContent-Length: 2\r\n\r\n[]",
            800_000_000,
            "Ok(None)",
        ),
    ] {
        let listen = address();
        let raw = format!("[\"{listen}\",500000000,{delay}]");
        let mut command = command();
        command
            .args(flags)
            .arg("--network")
            .arg(format!("--net-listen={listen}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let held_stdout = (delay > 0).then(|| blocked_stdout(&mut command));
        let mut worker = WorkerChild(Some(command.spawn().unwrap()));
        let child = worker.0.as_mut().unwrap();
        drop(command);
        child
            .stdin
            .take()
            .unwrap()
            .write_all(raw.as_bytes())
            .unwrap();
        let wire = request(listen, data);
        let buffered = held_stdout.map(|(mut reader, bytes)| {
            assert!(
                child.try_wait().unwrap().is_none(),
                "worker exited before the client saw EOF"
            );
            drop(
                TcpListener::bind(listen)
                    .expect("worker releases listener before writing its result"),
            );
            assert_eq!(
                io::copy(&mut reader.by_ref().take(bytes), &mut io::sink()).unwrap(),
                bytes
            );
            let mut result = Vec::new();
            reader.read_to_end(&mut result).unwrap();
            result
        });
        let mut native = worker.0.take().unwrap().wait_with_output().unwrap();
        if let Some(buffered) = buffered {
            native.stdout = buffered;
        }
        drop(TcpListener::bind(listen).expect("native task releases listener before returning"));

        let listen = address();
        let input = format!("[\"{listen}\",500000000,{delay}]");
        let expected_wire = std::thread::scope(|scope| {
            let peer = scope.spawn(|| request(listen, data));
            let grants = EffectGrants::default()
                .net_listen(listen)
                .timer()
                .monotonic_clock();
            let mut provider = StreamProvider::<Vec<u8>>::new(None).with_system_clock();
            let mut transport = LoopbackTransport::default();
            let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants)
                .with_network(&mut transport);
            let plan = linked.scalar_plan().unwrap();
            let shown = plan.reference(&input, false, &mut bindings).unwrap().0;
            assert_eq!(shown, format!("⟨result: {expected}⟩"));
            let expected_wire = peer.join().unwrap();
            drop(
                TcpListener::bind(listen)
                    .expect("reference task releases listener before returning"),
            );
            expected_wire
        });
        assert_eq!(wire, expected_wire);
        if expected.starts_with("Err") {
            assert!(!native.status.success());
            let failure: Value = serde_json::from_slice(&native.stderr).unwrap();
            assert_eq!(failure["class"], "host_operation");
            assert!(failure["message"].as_str().unwrap().contains("Protocol"));
            assert!(wire.is_empty());
        } else {
            assert_native_eq(native, format!("⟨result: {expected}⟩\n"));
            if delay == 0 {
                assert!(wire.starts_with(b"HTTP/1.1 200"));
                assert!(wire.ends_with(b"\r\n\r\narray"));
            } else {
                assert!(wire.is_empty());
            }
        }
    }
}

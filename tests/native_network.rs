//! Sockets in packaged programs (bn-19f2): the interpreter, a stock build and
//! packaged builds as they ship, each with the same peer at the other end. The
//! interpreter runs through the library, because the command has no network
//! flags. Every run gets free loopback ports of its own.
#![cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, Program, distribution::llvm_helper, finish, limited, start, text};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Read, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    slice,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU16, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use tessera::modules::{
    ConnectTarget, EffectBindings, EffectGrants, Linked, LoopbackTransport, Project, StreamProvider,
};

const PROGRAM: &str = "tests/fixtures/network/packaged.tes";
const WITH_TASKS: &str = "tests/fixtures/network/packaged-tasks.tes";
/// Packaged builds refuse a program that has sockets and tasks. This is the end
/// of the message; without the refusal, they join the comparison again.
const NO_TASKS: &str =
    "do not support sockets in a program that opens a task scope or group yet (bn-3sz2x)";
const POST: &str = "POST /work HTTP/1.1\r\nHost: local\r\nContent-Length: 2\r\n\r\nhi";
const FLAGS: [&str; 6] = [
    "--network",
    "--net-listen=AT",
    "--net-connect=tcp,HOST,PEER",
    "--stdout",
    "--clock-monotonic",
    "--timer",
];

/// The other end: a client of the address that the program listens at, or a
/// server. What it saw is compared too.
type Peer = fn(SocketAddr, TcpListener) -> String;

#[derive(Clone)]
struct Case {
    /// JSON, where AT and PEER stand for the two addresses. In a flag, HOST is
    /// the IP address of PEER, and SELF that of AT.
    input: String,
    peer: Peer,
    /// What the output must contain, so that no case agrees by accident.
    shows: &'static str,
    /// Whether a deadline must end the wait for a socket. Otherwise that takes
    /// 2 s and has the same result.
    quick: bool,
}

const SOCKET_TIMEOUT: Duration = Duration::from_secs(2);

fn case(step: &str, n: i64, peer: Peer, shows: &'static str) -> Case {
    Case {
        input: json!([step, "AT", "PEER", n]).to_string(),
        peer,
        shows,
        quick: false,
    }
}

#[derive(Debug, PartialEq)]
struct Seen {
    ok: bool,
    stdout: String,
    failure: Value,
    peer: String,
}

/// An address for one run. The test holds a port of 127.0.0.1 to its end, so
/// another test has another port, and each run has a loopback address of its own
/// with this one.
fn address() -> SocketAddr {
    static PORT: OnceLock<TcpListener> = OnceLock::new();
    static NEXT: AtomicU16 = AtomicU16::new(1);
    let held = PORT.get_or_init(|| TcpListener::bind("127.0.0.1:0").unwrap());
    let [high, low] = NEXT.fetch_add(1, Ordering::Relaxed).to_be_bytes();
    SocketAddr::from(([127, 64, high, low], held.local_addr().unwrap().port()))
}

/// Held while a program starts. Until then, the new process has a copy of every
/// socket of this one, which keeps open what is closed here.
static STARTING: Mutex<()> = Mutex::new(());

/// Close a socket where the program must see that at once.
fn closed(socket: impl Sized) {
    let _none = STARTING.lock().unwrap();
    drop(socket);
}

fn dial(at: SocketAddr) -> TcpStream {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        match TcpStream::connect(at) {
            Ok(stream) => return stream,
            Err(error) => assert!(Instant::now() < end, "no server at {at}: {error}"),
        }
        thread::sleep(Duration::from_millis(2));
    }
}

/// Everything until the other end closes the connection, and how it ended.
fn rest(mut stream: TcpStream) -> String {
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut bytes = Vec::new();
    let end = stream.read_to_end(&mut bytes).map_err(|e| e.kind());
    format!("{} {:?}", String::from_utf8(bytes).unwrap(), end.err())
}

/// Send all of a request, and read the answer.
fn exchange(at: SocketAddr, request: &str) -> String {
    let mut stream = dial(at);
    stream.write_all(request.as_bytes()).unwrap();
    stream.shutdown(Shutdown::Write).unwrap();
    rest(stream)
}

fn nobody(_: SocketAddr, _: TcpListener) -> String {
    String::new()
}

/// The next connection, or `None` if the program makes none.
fn accepted(server: &TcpListener) -> Option<TcpStream> {
    server.set_nonblocking(true).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        if let Ok((stream, _)) = server.accept() {
            stream.set_nonblocking(false).unwrap();
            return Some(stream);
        }
        thread::sleep(Duration::from_millis(2));
    }
    None
}

/// Accept one connection, and read until the program closes it.
fn hold(_: SocketAddr, server: TcpListener) -> String {
    accepted(&server).map_or_else(|| "no connection".into(), rest)
}

/// Leave at once: the other end gets a reset, not the end of the stream.
fn reset(stream: TcpStream) {
    let linger = libc::linger {
        l_onoff: 1,
        l_linger: 0,
    };
    let size = size_of::<libc::linger>() as libc::socklen_t;
    // SAFETY: the option takes this struct.
    let set = unsafe {
        let value = (&raw const linger).cast();
        let fd = stream.as_raw_fd();
        libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_LINGER, value, size)
    };
    assert_eq!(set, 0);
    closed(stream);
}

#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Vec<u8>>>);

impl Write for Shared {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Run with the grants that the flags name.
fn interpret(linked: &Linked, input: &str, flags: &[String]) -> (bool, String, Value) {
    let mut grants = EffectGrants::default();
    let mut bound = false;
    for flag in flags {
        grants = match flag.split_once('=').unwrap_or((flag, "")) {
            ("--stdout", _) => grants.stdout(),
            ("--clock-monotonic", _) => grants.monotonic_clock(),
            ("--timer", _) => grants.timer(),
            ("--net-listen", at) => grants.net_listen(at.parse().unwrap()),
            ("--net-connect", target) => {
                let at = target.rsplit(',').next().unwrap();
                grants.net_connect(ConnectTarget::tcp(at.parse().unwrap()))
            }
            ("--network", _) => {
                bound = true;
                grants
            }
            _ => panic!("{flag}"),
        };
    }
    let out = Shared::default();
    let mut provider = StreamProvider::new(Some(out.clone())).with_system_clock();
    let mut transport = LoopbackTransport::default();
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    if bound {
        bindings = bindings.with_network(&mut transport);
    }
    let plan = linked.ordered_plan().unwrap().unwrap();
    let result = plan
        .preflight(&bindings)
        .and_then(|()| plan.run_entry(input, false, &mut bindings));
    let mut stdout = String::from_utf8(out.0.lock().unwrap().clone()).unwrap();
    match result {
        Ok((result, _)) => {
            stdout += &result;
            stdout.push('\n');
            (true, stdout, Value::Null)
        }
        Err(failure) => (false, stdout, serde_json::to_value(&failure).unwrap()),
    }
}

struct Built {
    linked: Linked,
    binaries: Vec<(&'static str, PathBuf)>,
}

impl Built {
    /// `refused` says that packaged builds must refuse the program.
    fn new(packaged: &Packaged, name: &str, source: &Path, refused: bool) -> Self {
        let program = Program {
            name,
            source: source.to_owned(),
            only: None,
            stock: true,
            fusion: false,
            effects: true,
            flags: &[],
            grants: &[],
        };
        let linked = Project::load(source).unwrap().link().unwrap();
        let backends = ["rust"].into_iter().chain(llvm_helper::backends());
        let build = |backend| {
            let (built, binary) = packaged.build(&program, backend);
            if refused && backend != "rust" {
                assert!(!built.status.success() && !binary.exists(), "{name}");
                assert!(text(&built.stderr).contains(NO_TASKS), "{name}: {built:?}");
                return None;
            }
            assert!(built.status.success(), "{name} {backend}: {built:?}");
            Some((backend, binary))
        };
        Self {
            linked,
            binaries: backends.filter_map(build).collect(),
        }
    }

    fn on(&self, engine: Option<&Path>, case: &Case, flags: &[&str]) -> Seen {
        let at = address();
        let server = TcpListener::bind(address()).unwrap();
        let peer = server.local_addr().unwrap();
        let named = |text: &str| {
            text.replace("PEER", &peer.to_string())
                .replace("HOST", &peer.ip().to_string())
                .replace("SELF", &at.ip().to_string())
                .replace("AT", &at.to_string())
        };
        let hidden = |text: &str| {
            text.replace(&peer.to_string(), "PEER")
                .replace(&at.to_string(), "AT")
        };
        let flags: Vec<_> = flags.iter().map(|flag| named(flag)).collect();
        let input = named(&case.input);
        let run = case.peer;
        let other = thread::spawn(move || run(at, server));
        let (ok, stdout, failure) = match engine {
            None => interpret(&self.linked, &input, &flags),
            Some(binary) => {
                let mut command = limited(binary);
                command.args(&flags).arg("--json");
                let child = {
                    let _alone = STARTING.lock().unwrap();
                    start(&mut command)
                };
                let output = finish(child, &input);
                let stderr = text(&output.stderr);
                let failure = if stderr.is_empty() {
                    Value::Null
                } else {
                    serde_json::from_str(stderr).unwrap_or_else(|_| stderr.into())
                };
                let stdout = text(&output.stdout).to_owned();
                (output.status.success(), stdout, failure)
            }
        };
        Seen {
            ok,
            stdout: hidden(&stdout),
            failure: serde_json::from_str(&hidden(&failure.to_string())).unwrap(),
            peer: other.join().unwrap(),
        }
    }

    /// A busy machine can delay a run, but not each of three.
    fn timed(&self, engine: Option<&Path>, case: &Case, flags: &[&str]) -> Seen {
        for _ in 0..3 {
            let start = Instant::now();
            let seen = self.on(engine, case, flags);
            if !case.quick || start.elapsed() < SOCKET_TIMEOUT {
                return seen;
            }
        }
        panic!("{engine:?} {}: no deadline ended a wait", case.input);
    }

    /// Cases and engines run side by side, because many cases wait for a timeout.
    /// Only the interpreter goes first: its sockets are in this process, and a
    /// program that starts would keep them open for a moment.
    fn compare(&self, cases: &[Case], flags: &[&str]) {
        let cases: Vec<_> = cases.iter().map(|case| (case, OnceLock::new())).collect();
        packaged::each(&cases, |(case, run)| {
            run.set(self.timed(None, case, flags)).unwrap();
        });
        packaged::each(&cases, |(case, run)| {
            let run = run.get().unwrap();
            thread::scope(|scope| {
                for (backend, binary) in &self.binaries {
                    scope.spawn(move || {
                        let seen = self.timed(Some(binary), case, flags);
                        assert_eq!(&seen, run, "{backend} {} {flags:?}", case.input);
                    });
                }
            });
            let shown = format!("{} {} {}", run.stdout, run.failure, run.peer);
            // The result is a text in quotes, with more of them inside.
            let shown = shown.replace('\\', "");
            assert!(shown.contains(case.shows), "{}: {shown}", case.input);
        });
    }
}

/// One stock build serves all cases, which run side by side.
#[test]
fn sockets_do_the_same_as_in_run() {
    let packaged = Packaged::new();
    let built = Built::new(&packaged, "sockets", Path::new(PROGRAM), false);
    let cases = [clients(), servers(), names()].concat();
    built.compare(&cases, &FLAGS);
    flags(&built);
}

/// The interpreter and stock agree, and packaged builds say what is missing.
#[test]
fn sockets_and_tasks_do_the_same_as_in_run() {
    let packaged = Packaged::new();
    let built = Built::new(&packaged, "tasks", Path::new(WITH_TASKS), true);
    built.compare(&endings(), &FLAGS);
}

/// One HTTP exchange, or the other steps that wait for a client.
fn clients() -> Vec<Case> {
    let mut cases = vec![
        case(
            "exchange",
            200,
            |at, _| exchange(at, POST),
            "target: \"/work\"",
        ),
        case(
            "exchange",
            204,
            |at, _| exchange(at, "GET / HTTP/1.1\r\nHost: a\r\n\r\n"),
            "HTTP/1.1 204",
        ),
        case("exchange", 204, |at, _| exchange(at, POST), "Err(Protocol)"),
        case(
            "exchange",
            70_000,
            |at, _| exchange(at, POST),
            "sent: Err(Protocol)",
        ),
        case(
            "exchange",
            404,
            |at, _| exchange(at, "HEAD /x?y=1 HTTP/1.1\r\nHost: a\r\n\r\n"),
            "/x?y=1",
        ),
        // The body in chunks, one less and one more than the limit of 64.
        case(
            "exchange",
            200,
            |at, _| exchange(at, &chunked(64)),
            "sent: Ok",
        ),
        case(
            "exchange",
            200,
            |at, _| exchange(at, &chunked(65)),
            "Err(LimitExceeded)",
        ),
        // A client that says how much is too much, and one with a long head.
        case(
            "exchange",
            200,
            |at, _| {
                exchange(
                    at,
                    "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 65\r\n\r\n",
                )
            },
            "Err(LimitExceeded)",
        ),
        case(
            "exchange",
            200,
            |at, _| {
                let mut stream = dial(at);
                let long = "a".repeat(9000);
                let head = format!("GET / HTTP/1.1\r\nHost: a\r\nLong: {long}\r\n\r\n");
                let _ = stream.write_all(head.as_bytes());
                // What was not read makes the end a reset.
                rest(stream).split(' ').next().unwrap().to_owned()
            },
            "Err(LimitExceeded)",
        ),
        // Sent in pieces that split the head and the body.
        case(
            "exchange",
            200,
            |at, _| {
                let mut stream = dial(at);
                stream.set_nodelay(true).unwrap();
                for piece in POST.as_bytes().chunks(7) {
                    stream.write_all(piece).unwrap();
                    thread::sleep(Duration::from_millis(3));
                }
                rest(stream)
            },
            "HTTP/1.1 200",
        ),
        // A client that sends nothing, and one that sends too slowly. The limit
        // is for the request, not for each read.
        case(
            "exchange",
            200,
            |at, _| rest(dial(at)),
            "accepted\n⟨result: \"Err(TimedOut)\"⟩",
        ),
        case(
            "exchange",
            200,
            |at, _| {
                let mut stream = dial(at);
                for piece in POST.as_bytes().chunks(8) {
                    if stream.write_all(piece).is_err() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(400));
                }
                String::new()
            },
            "Err(TimedOut)",
        ),
        // A client that leaves before the answer.
        case(
            "late",
            100,
            |at, _| {
                let mut stream = dial(at);
                stream.write_all(POST.as_bytes()).unwrap();
                thread::sleep(Duration::from_millis(50));
                reset(stream);
                String::new()
            },
            "Err(Unavailable)",
        ),
        case(
            "echo",
            3,
            |at, _| {
                let mut stream = dial(at);
                stream.write_all(b"hello").unwrap();
                rest(stream)
            },
            "hello",
        ),
        // One read returns at most 8192 bytes, and none at the end.
        case(
            "echo",
            100_000,
            |at, _| exchange(at, &"x".repeat(5000)),
            "xxx",
        ),
    ];
    // Requests that are cut off, or that this server does not take.
    let bad: &[Peer] = &[
        |at, _| exchange(at, ""),
        |at, _| exchange(at, "POST / HTTP/1.1\r\nHost"),
        |at, _| exchange(at, &POST[..POST.len() - 1]),
        |at, _| exchange(at, "nonsense\r\n\r\n"),
        |at, _| {
            exchange(
                at,
                "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\nx",
            )
        },
        |at, _| exchange(at, "GET http://a/ HTTP/1.1\r\nHost: a\r\n\r\n"),
        |at, _| {
            exchange(
                at,
                "GET / HTTP/1.1\r\nHost: a\r\nUpgrade: h2c\r\nConnection: upgrade\r\n\r\n",
            )
        },
        |at, _| {
            exchange(
                at,
                "POST / HTTP/1.1\r\nHost: a\r\nExpect: 100-continue\r\nContent-Length: 1\r\n\r\nx",
            )
        },
    ];
    let bad = bad
        .iter()
        .map(|peer| case("exchange", 200, *peer, "Err(Protocol)"));
    cases.extend(bad);
    cases
}

fn chunked(size: usize) -> String {
    let body = "b".repeat(size);
    format!(
        "POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n{size:x}\r\n{body}\r\n0\r\n\r\n"
    )
}

/// The program connects to these.
fn servers() -> Vec<Case> {
    let answer: Peer = |_, server| {
        let mut stream = accepted(&server).expect("a connection");
        let mut ping = [0; 4];
        stream.read_exact(&mut ping).unwrap();
        stream.write_all(b"pong!").unwrap();
        text(&ping).to_owned()
    };
    vec![
        case("call", 100, answer, "ping"),
        case("call", 0, answer, "Ok([])"),
        case("call", 100, hold, "Err(TimedOut)"),
        // The first connection ends with a reset. The second one is new, and
        // nothing that the program does to the first may reach it.
        case(
            "stale",
            0,
            |_, server| {
                reset(accepted(&server).expect("the first connection"));
                let mut second = accepted(&server).expect("the second one");
                second.write_all(b"new!").unwrap();
                rest(second)
            },
            r#"Ok(["Err(Unavailable)", "Err(BrokenPipe)", "Err(NotFound)", "Err(NotFound)", "Err(NotFound)", "Ok([110, 101, 119, 33])", "Err(NotFound)"])"#,
        ),
        case("kinds", 0, hold, "Err(InvalidName)"),
        // The limit is 64 sockets.
        case("many", 66, hold, "result: \"2\""),
    ]
}

/// Sockets that a task, a scope or a deadline ends.
fn endings() -> Vec<Case> {
    let quick = |step, n, peer, shows| Case {
        quick: true,
        ..case(step, n, peer, shows)
    };
    vec![
        // The third child does connect, so somebody must listen.
        case("denied", 0, hold, "Err(Denied)"),
        case("ends", 0, nobody, "Ok(())"),
        case("cancelled", 0, nobody, r#"["Err(Unavailable)", "Ok(())"]"#),
        quick("waits", 300, nobody, "timedOut: true"),
        quick("waits", 400, |at, _| rest(dial(at)), "accepted"),
        // The outer deadline, or that of the group, is at 200 ms.
        quick("inner", 200, nobody, "timedOut: true"),
        quick("inner", 500, nobody, "group ended"),
        case(
            "waits",
            1500,
            |at, _| exchange(at, POST),
            "received\n⟨result: \"[\"⟨value: Some(Ok(())) ∥ timedOut: false",
        ),
        quick(
            "groups",
            300,
            nobody,
            r#"["true", "true", "true", "Ok(())"]"#,
        ),
    ]
}

/// Addresses that this program may not use, or that are none.
fn names() -> Vec<Case> {
    [
        "nowhere",
        "127.0.0.1:0",
        "0.0.0.0:80",
        "localhost:80",
        "127.0.0.1:1",
        "192.0.2.1:80",
        "",
    ]
    .iter()
    .map(|at| Case {
        input: json!(["names", at, "PEER", 0]).to_string(),
        peer: nobody,
        shows: "Err(",
        quick: false,
    })
    .collect()
}

fn flags(built: &Built) {
    let post: Peer = |_, _| String::new();
    let denied = case("exchange", 200, post, "Err(Denied)");
    let without = |missing: &str| -> Vec<_> {
        let kept = FLAGS.iter().filter(|flag| !flag.starts_with(missing));
        kept.copied().collect()
    };
    built.compare(slice::from_ref(&denied), &without("--net-listen"));
    let call = case("call", 4, post, "Err(Denied)");
    built.compare(slice::from_ref(&call), &without("--net-connect"));
    // Nobody ever listens at AT.
    let refused = Case {
        input: json!(["call", "AT", "AT", 4]).to_string(),
        shows: "Err(",
        ..call.clone()
    };
    let to_self = [&FLAGS[..], &["--net-connect=tcp,SELF,AT"]].concat();
    built.compare(slice::from_ref(&refused), &to_self);
    // The address of the other side is no grant for this one.
    let other = without("--net-listen")
        .into_iter()
        .chain(["--net-listen=PEER"]);
    built.compare(slice::from_ref(&denied), &other.collect::<Vec<_>>());
    // Without a transport, nothing runs, and the input is not looked at.
    let unread = Case {
        input: "not JSON".into(),
        peer: nobody,
        shows: "missing_provider",
        quick: false,
    };
    built.compare(slice::from_ref(&unread), &without("--network"));
    // Flags that a launch refuses. The command has none of these.
    for flag in [
        "--net-listen=192.0.2.1:80",
        "--net-listen",
        "--net-connect=tcp,localhost,127.0.0.1:80",
        "--net-connect=https,127.0.0.1,127.0.0.1:80",
        "--net-other=1",
    ] {
        let flags = [&FLAGS[..], &[flag]].concat();
        let binaries = built.binaries.iter();
        let mut seen =
            binaries.map(|(backend, binary)| (*backend, built.on(Some(binary), &unread, &flags)));
        let (_, stock) = seen.next().unwrap();
        assert!(!stock.ok && stock.stdout.is_empty(), "{flag}: {stock:?}");
        for (backend, seen) in seen {
            // Every flag that `tessera run` does not take has this class there.
            assert_eq!(seen.failure["class"], "diagnostic", "{backend} {flag}");
            let message = |seen: &Seen| (seen.ok, seen.failure["message"].clone());
            assert_eq!(message(&seen), message(&stock), "{backend} {flag}");
            assert_eq!(seen.stdout, "", "{backend} {flag}");
        }
    }
}

/// The example package answers a request, and stops at its deadline. Packaged
/// builds refuse it for now, because it runs a task.
#[test]
fn the_http_service_answers() {
    let packaged = Packaged::new();
    // The entry is not that of the package, so it needs a folder of its own.
    let folder = tempfile::tempdir().unwrap();
    for file in ["worker.tes", "service.tes"] {
        let source = Path::new("examples/packages/http-service/src").join(file);
        fs::copy(source, folder.path().join(file)).unwrap();
    }
    let built = Built::new(
        &packaged,
        "http-service",
        &folder.path().join("worker.tes"),
        true,
    );
    let flags = [
        "--network",
        "--net-listen=AT",
        "--clock-monotonic",
        "--timer",
    ];
    let serve = |budget_ms: u64, delay_ms: u64, peer: Peer, shows| Case {
        input: json!(["AT", budget_ms * 1_000_000, delay_ms * 1_000_000]).to_string(),
        peer,
        shows,
        quick: budget_ms < 1000,
    };
    let cases = [
        serve(1900, 0, |at, _| exchange(at, POST), "invalid JSON"),
        serve(
            1900,
            0,
            |at, _| {
                exchange(
                    at,
                    "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 2\r\n\r\n[]",
                )
            },
            "array",
        ),
        serve(300, 5000, |at, _| exchange(at, POST), "Ok(None)"),
        serve(300, 0, nobody, "Ok(None)"),
        serve(1900, 0, |at, _| exchange(at, "POST"), "Protocol"),
    ];
    built.compare(&cases, &flags);
}

/// A package manifest allows less than the launch.
#[test]
fn a_package_limits_its_sockets() {
    let packaged = Packaged::new();
    let folder = tempfile::tempdir().unwrap();
    fs::create_dir(folder.path().join("src")).unwrap();
    fs::write(
        folder.path().join("src/main.tes"),
        "use std.net (connect, listen)
said(result) ←
  match result
    Ok(_) → \"fine\"
    Err(error) → f\"{error}\"
main(listens, connects) : Seq String × Seq String → Seq String ←
  concat([map(at ↦ said(listen(at)), listens), map(at ↦ said(connect(at)), connects)])
use std.seq (concat)
",
    )
    .unwrap();
    let (allowed, refused) = (address(), address());
    let host = allowed.ip();
    fs::write(
        folder.path().join("tessera.toml"),
        format!(
            "[package]\nname = \"limits\"\nversion = \"0.1.0\"\n[grants]\n\
             net_listen = [\"{allowed}\"]\n\
             net_connect = [{{ scheme = \"tcp\", host = \"{host}\", endpoint = \"{allowed}\" }}, \
             {{ scheme = \"https\", host = \"example.org\", endpoint = \"192.0.2.1:443\" }}]\n"
        ),
    )
    .unwrap();
    let built = Built::new(&packaged, "limits", folder.path(), false);
    let listener = TcpListener::bind(allowed).unwrap();
    let flags: Vec<_> = [allowed, refused]
        .iter()
        .flat_map(|at| {
            let ip = at.ip();
            [
                format!("--net-listen={at}"),
                format!("--net-connect=tcp,{ip},{at}"),
            ]
        })
        .chain(["--network".to_owned()])
        .collect();
    let flags: Vec<_> = flags.iter().map(String::as_str).collect();
    let case = Case {
        input: json!([[allowed, refused], [allowed, refused]]).to_string(),
        peer: nobody,
        // The address is in use here, so only a permitted `listen` gets that far.
        shows: "[\"Unavailable\", \"Denied\", \"fine\", \"Denied\"]",
        quick: false,
    };
    built.compare(&[case], &flags);
    drop(listener);
}

/// Programs without sockets, and those without HTTP, have none of that code,
/// with either linker.
#[test]
fn only_programs_with_sockets_have_their_code() {
    let packaged = Packaged::new();
    let print = "use std.io (print)\nmain() : () → Result Unit IOError ← print(\"hello\")\n";
    let tasks = "use std.task as task
use std.time as clock
main(n) : Int → Int ← task.scope(run(n))
run(n, unit) : Int × Unit → Int ←
  joined ← task.joinUntil(task.spawn(work(n), []), clock.after(clock.monotonicNow(), clock.seconds(1)))
  match joined.value
    Some(value) → value
    None → 0
work(n, unit) : Int × Unit → Int ← n + 1
";
    let tcp = "use std.net (connect, close)
main(at) : String → Result Unit IOError ←
  socket ← connect(at)?
  close(socket)
";
    let serve = "use std.net (listen, accept)
use std.http (receive, respond)
main(at) : String → Result Unit IOError ←
  listener ← listen(at)?
  connection ← accept(listener)?
  request ← receive(connection, 9)?
  respond(request.reply, 200, request.body)
";
    let has = |binary: &Path, text: &str| {
        let bytes = fs::read(binary).unwrap();
        bytes.windows(text.len()).any(|at| at == text.as_bytes())
    };
    for (name, body, sockets, http) in [
        ("print", print, false, false),
        ("tasks", tasks, false, false),
        ("tcp", tcp, true, false),
        ("serve", serve, true, true),
    ] {
        let mut program = packaged.program(name, body);
        // Without the flag, the build chooses by the effects of the program.
        program.effects = name != "serve";
        for (backend, linker) in packaged::backends()
            .into_iter()
            .flat_map(|backend| [(backend, "system"), (backend, "builtin")])
        {
            program.flags = match linker {
                "system" => &["--linker", "system"],
                _ => &["--linker", "builtin"],
            };
            let (built, binary) = packaged.build(&program, backend);
            assert!(built.status.success(), "{name} {backend}: {built:?}");
            // A flag, and a text from the code that reads a request.
            let found = (
                has(&binary, "--net-listen"),
                has(&binary, "transfer-encoding"),
            );
            assert_eq!(found, (sockets, http), "{name} {backend} {linker}");
            fs::remove_file(binary).unwrap();
        }
    }
}

/// What needs names or URLs comes later. A package that has no launcher for
/// sockets is refused too, and still builds everything else.
#[test]
fn refusals_name_what_is_missing() {
    let packaged = Packaged::new();
    let mut program = packaged.program("refused", "");
    program.effects = true;
    let mut refuse = |fixture: &str, expected: &str| {
        program.source = Path::new("tests/fixtures").join(fixture);
        for backend in packaged::backends() {
            let (built, binary) = packaged.build(&program, backend);
            let stderr = text(&built.stderr);
            assert!(!built.status.success() && !binary.exists(), "{fixture}");
            assert!(stderr.contains(expected), "{fixture} {backend}: {stderr}");
        }
    };
    refuse("network/tcp.tes", "\"operation\":\"resolve\"");
    refuse("network/get.tes", "\"operation\":\"get\"");
    let manifest = packaged.dir.path().join("runtime/runtime-manifest.json");
    let mut parts: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    for (field, name) in [
        ("components", "native-network-v1"),
        ("component_requirements", "native-network-v1"),
        ("tools", "native-network-v1-image"),
    ] {
        let removed = parts[field].as_object_mut().unwrap().remove(name);
        assert!(removed.is_some(), "{field}");
    }
    fs::write(&manifest, serde_json::to_vec(&parts).unwrap()).unwrap();
    refuse("network/serve.tes", "native-network-v1");
    program.source = Path::new("tests/fixtures/native-coverage/task-deadlines.tes").into();
    for backend in packaged::backends() {
        let (built, _) = packaged.build(&program, backend);
        assert!(built.status.success(), "{backend}: {built:?}");
    }
}

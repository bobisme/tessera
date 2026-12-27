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
    ConnectTarget, EffectBindings, EffectGrants, Linked, LoopbackTransport, NetworkScheme, Project,
    ResolveTarget, StreamProvider,
};

const PROGRAM: &str = "tests/fixtures/network/packaged.tes";
const WITH_TASKS: &str = "tests/fixtures/network/packaged-tasks.tes";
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
    /// JSON, where AT and PEER stand for the two addresses, and PORT for the
    /// port of PEER. In a flag, HOST is the IP address of PEER, and SELF that of
    /// AT.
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
    let mut transport = LoopbackTransport::default();
    for flag in flags {
        grants = match flag.split_once('=').unwrap_or((flag, "")) {
            ("--stdout", _) => grants.stdout(),
            ("--clock-monotonic", _) => grants.monotonic_clock(),
            ("--timer", _) => grants.timer(),
            ("--net-listen", at) => grants.net_listen(at.parse().unwrap()),
            ("--net-connect", target) => {
                let [scheme, host, at] = target.split(',').collect::<Vec<_>>()[..] else {
                    panic!("{flag}")
                };
                let mut target = ConnectTarget::tcp(at.parse().unwrap());
                if scheme == "http" {
                    target.scheme = NetworkScheme::Http;
                    target.host = host.into();
                }
                grants.net_connect(target)
            }
            ("--net-resolve", target) => {
                let (host, port) = target.split_once(',').unwrap();
                let (host, port) = (host.into(), port.parse().unwrap());
                grants.net_resolve(ResolveTarget { host, port })
            }
            ("--net-host", name) => {
                let (host, ip) = name.split_once(',').unwrap();
                transport = transport.with_host(host, ip.parse().unwrap());
                grants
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
    fn new(packaged: &Packaged, name: &str, source: &Path) -> Self {
        let program = Program {
            name,
            source: source.to_owned(),
            only: None,
            stock: true,
            fusion: false,
            effects: true,
            flags: &[],
            grants: &[],
            at_limit: false,
        };
        let linked = Project::load(source).unwrap().link().unwrap();
        let backends = ["rust"].into_iter().chain(llvm_helper::backends());
        let build = |backend| {
            let (built, binary) = packaged.build(&program, backend);
            assert!(built.status.success(), "{name} {backend}: {built:?}");
            (backend, binary)
        };
        Self {
            linked,
            binaries: backends.map(build).collect(),
        }
    }

    fn on(&self, engine: Option<&Path>, case: &Case, flags: &[&str]) -> Seen {
        let at = address();
        let server = TcpListener::bind(address()).unwrap();
        let peer = server.local_addr().unwrap();
        let named = |text: &str| {
            text.replace("PEER", &peer.to_string())
                .replace("HOST", &peer.ip().to_string())
                .replace("PORT", &peer.port().to_string())
                .replace("SELF", &at.ip().to_string())
                .replace("AT", &at.to_string())
        };
        let hidden = |text: &str| {
            text.replace(&peer.to_string(), "PEER")
                .replace(&at.to_string(), "AT")
                .replace(&peer.ip().to_string(), "HOST")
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
            peer: hidden(&other.join().unwrap()),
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
    let built = Built::new(&packaged, "sockets", Path::new(PROGRAM));
    let cases = [clients(), servers(), names()].concat();
    built.compare(&cases, &FLAGS);
    flags(&built);
}

/// Which sockets a task may use, and when they close. What other tasks do while
/// one waits is in `socket_waits.rs`.
#[test]
fn sockets_and_tasks_do_the_same_as_in_run() {
    let packaged = Packaged::new();
    let built = Built::new(&packaged, "tasks", Path::new(WITH_TASKS));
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
        // nothing that the program does to the first may reach it. The program
        // writes first: a reset before it has seen its connection is an error of
        // `connect`, and there is no second one.
        case(
            "stale",
            0,
            |_, server| {
                let mut first = accepted(&server).expect("the first connection");
                first.read_exact(&mut [0; 4]).unwrap();
                reset(first);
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

/// A launch that may use these names. `other.test` has an address, but no grant
/// to connect to it. `missing.test` has a grant and no address.
const CLIENT_FLAGS: [&str; 16] = [
    "--network",
    "--net-connect=http,HOST,PEER",
    "--net-connect=http,fixture.test,PEER",
    "--net-connect=http,xn--bcher-kva.test,PEER",
    "--net-host=fixture.test,HOST",
    "--net-host=xn--bcher-kva.test,HOST",
    "--net-host=other.test,HOST",
    "--net-host=other.test.,::1",
    "--net-resolve=fixture.test,PORT",
    "--net-resolve=fixture.test,1",
    "--net-resolve=xn--bcher-kva.test,PORT",
    "--net-resolve=other.test,PORT",
    "--net-resolve=missing.test,PORT",
    "--net-resolve=127.0.0.1,80",
    "--net-resolve=::1,80",
    "--net-resolve=192.0.2.1,80",
];

/// The next request, without the address in it.
fn request(server: &TcpListener) -> Option<(TcpStream, String)> {
    let mut stream = accepted(server)?;
    let limit = Some(Duration::from_secs(20));
    stream.set_read_timeout(limit).unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        match stream.read(&mut byte) {
            Ok(1) => head.push(byte[0]),
            end => return Some((stream, format!("{head:?} {end:?}"))),
        }
    }
    let port = server.local_addr().unwrap().port().to_string();
    let head = String::from_utf8(head).unwrap();
    Some((stream, here(server, &head).replace(&port, "PORT")))
}

fn here(server: &TcpListener, text: &str) -> String {
    text.replace(&server.local_addr().unwrap().to_string(), "PEER")
}

/// Answer one request after the other, each on a connection of its own. Say what
/// they were, and whether another one came.
fn answer(server: &TcpListener, replies: &[&str]) -> String {
    let at = server.local_addr().unwrap();
    let mut seen = Vec::new();
    for reply in replies {
        let Some((mut stream, head)) = request(server) else {
            seen.push("no request".into());
            break;
        };
        seen.push(head);
        let reply = reply.replace("PEER", &at.to_string());
        let reply = reply.replace("PORT", &at.port().to_string());
        // A client that has read enough can be gone.
        let _ = stream.write_all(reply.as_bytes());
        let _ = stream.shutdown(Shutdown::Write);
        closed(stream);
    }
    thread::sleep(Duration::from_millis(100));
    seen.push(match server.accept() {
        Ok(_) => "one more".into(),
        Err(_) => "no more".into(),
    });
    seen.join(" ")
}

const FINE: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
const AGAIN: &str = "HTTP/1.1 302 Found\r\nLocation: /next\r\nContent-Length: 0\r\n\r\n";

fn client(step: &str, at: &str, n: i64, peer: Peer, shows: &'static str) -> Case {
    Case {
        input: json!([step, at, n]).to_string(),
        peer,
        shows,
        quick: false,
    }
}

fn lookups() -> Vec<Case> {
    let resolve = |host, port, shows| client("resolve", host, port, nobody, shows);
    vec![
        resolve("fixture.test", 1, ":1\"])"),
        // The name is written in one form before anything is compared.
        resolve("FIXTURE.test", 1, ":1\"])"),
        resolve("127.0.0.1", 80, "Ok([\"127.0.0.1:80\"])"),
        resolve("0:0:0:0:0:0:0:1", 80, "Ok([\"[::1]:80\"])"),
        // Granted, but not of this machine.
        resolve("192.0.2.1", 80, "Err(Denied)"),
        resolve("fixture.test", 2, "Err(Denied)"),
        resolve("elsewhere.test", 1, "Err(Denied)"),
        resolve("fixture.test", 0, "Err(InvalidName)"),
        resolve("fixture.test", 65_537, "Err(InvalidName)"),
        resolve("fixture.test", -1, "Err(InvalidName)"),
        resolve("", 80, "Err(InvalidName)"),
        resolve("a b", 80, "Err(InvalidName)"),
        resolve(&"a".repeat(254), 80, "Err(InvalidName)"),
        client("resolve to resolve", "127.0.0.1", 80, nobody, ":80"),
        client("resolve to connect", "127.0.0.1", 80, nobody, "Err(Denied)"),
    ]
}

fn requests() -> Vec<Case> {
    let get = |url, peer, shows| client("get", url, 8, peer, shows);
    let fine: Peer = |_, server| answer(&server, &[FINE]);
    vec![
        get("http://PEER/a?b=c#d", fine, "body: [111, 107]"),
        get("http://fixture.test:PORT", fine, "GET / HTTP/1.1"),
        get("http://Bücher.test:PORT/ä", fine, "/%C3%A4"),
        client(
            "twice",
            "http://PEER/",
            8,
            |_, server| {
                answer(
                    &server,
                    &[FINE, "HTTP/1.1 404 No\r\nContent-Length: 0\r\n\r\n"],
                )
            },
            "status: 404",
        ),
        get("http://other.test:PORT/", nobody, "Err(Denied)"),
        get("http://missing.test:PORT/", nobody, "Err(NotFound)"),
        get("http://elsewhere.test:PORT/", nobody, "Err(Denied)"),
        get("https://PEER/", nobody, "Err(Denied)"),
        get("https://fixture.test:PORT/", nobody, "Err(Denied)"),
        get("http://192.0.2.1/", nobody, "Err(Denied)"),
        get("file:///etc/passwd", nobody, "Err(Denied)"),
        get("http://user@PEER/", nobody, "Err(InvalidName)"),
        get("nowhere", nobody, "Err(InvalidName)"),
        get("", nobody, "Err(InvalidName)"),
        get(
            &format!("http://PEER/{}", "a".repeat(4100)),
            nobody,
            "Err(LimitExceeded)",
        ),
        // The limit is looked at before the URL.
        client("get", "nowhere", -1, nobody, "Err(LimitExceeded)"),
        client("get", "nowhere", 1 << 21, nobody, "Err(LimitExceeded)"),
        client("get", "http://PEER/", 2, fine, "body: [111, 107]"),
        client("get", "http://PEER/", 1, fine, "Err(LimitExceeded)"),
        // Rights of a task.
        client("get to connect", "http://PEER/", 8, fine, "status: 200"),
        client("get to resolve", "http://PEER/", 8, nobody, "Err(Denied)"),
        client(
            "get to connect",
            "http://fixture.test:PORT/",
            8,
            nobody,
            "Err(Denied)",
        ),
        client(
            "get with both",
            "http://fixture.test:PORT/",
            8,
            fine,
            "status: 200",
        ),
        client(
            "get to connect",
            "http://PEER/",
            8,
            |_, server| {
                let to_name = "HTTP/1.1 302 Found\r\nLocation: http://fixture.test:PORT/\r\n\r\n";
                answer(&server, &[to_name])
            },
            "Err(Denied)",
        ),
        // The server never answers, or stops in the middle.
        get("http://PEER/", hold, "Err(TimedOut)"),
        get(
            "http://PEER/",
            |_, server| {
                let (mut stream, head) = request(&server).expect("a request");
                stream
                    .write_all(&FINE.as_bytes()[..FINE.len() - 1])
                    .unwrap();
                head + &rest(stream)
            },
            "Err(TimedOut)",
        ),
        // Three answers of 800 ms: the time is for all of them.
        get(
            "http://PEER/",
            |_, server| {
                for reply in [AGAIN, AGAIN, FINE] {
                    let (mut stream, _) = request(&server).expect("a request");
                    thread::sleep(Duration::from_millis(800));
                    let _ = stream.write_all(reply.as_bytes());
                    closed(stream);
                }
                String::new()
            },
            "Err(TimedOut)",
        ),
        // In pieces that split the head and the body.
        get(
            "http://PEER/",
            |_, server| {
                let (mut stream, head) = request(&server).expect("a request");
                stream.set_nodelay(true).unwrap();
                for piece in FINE.as_bytes().chunks(7) {
                    stream.write_all(piece).unwrap();
                    thread::sleep(Duration::from_millis(3));
                }
                head + &rest(stream)
            },
            "status: 200",
        ),
        get(
            "http://PEER/",
            |_, server| {
                let long = "a".repeat(9000);
                answer(
                    &server,
                    &[&format!("HTTP/1.1 200 OK\r\nLong: {long}\r\n\r\n")],
                )
            },
            "Err(LimitExceeded)",
        ),
    ]
}

/// What a server may answer.
fn answers() -> Vec<Case> {
    let get = |peer, shows| client("get", "http://PEER/a/b", 8, peer, shows);
    macro_rules! replies {
        ($($reply:expr),*) => { |_, server| answer(&server, &[$($reply),*]) };
    }
    vec![
        get(
            replies!(
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n1\r\nc\r\n0\r\n\r\n"
            ),
            "[97, 98, 99]",
        ),
        // The end of the connection ends the body.
        get(replies!("HTTP/1.0 200 OK\r\n\r\nabc"), "[97, 98, 99]"),
        get(replies!("HTTP/1.1 204 No\r\n\r\n"), "body: []"),
        get(
            replies!("HTTP/1.1 500 No\r\nContent-Length: 1\r\n\r\nx"),
            "status: 500",
        ),
        get(
            replies!("HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\n123456789"),
            "Err(LimitExceeded)",
        ),
        get(
            replies!("HTTP/1.0 200 OK\r\n\r\n123456789"),
            "Err(LimitExceeded)",
        ),
        get(
            replies!("HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nab"),
            "Err(Protocol)",
        ),
        get(
            replies!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n"),
            "Err(Protocol)",
        ),
        get(replies!(""), "Err(Protocol)"),
        get(replies!("nonsense\r\n\r\n"), "Err(Protocol)"),
        get(
            replies!("HTTP/1.1 600 No\r\nContent-Length: 0\r\n\r\n"),
            "Err(Protocol)",
        ),
        // Redirects: every status, four in a row, and one too many.
        get(replies!(AGAIN, FINE), "GET /next"),
        get(
            replies!("HTTP/1.1 301 M\r\nLocation: c\r\n\r\n", FINE),
            "GET /a/c",
        ),
        get(
            replies!(
                "HTTP/1.1 303 M\r\nLocation: http://fixture.test:PORT/x\r\n\r\n",
                FINE
            ),
            "status: 200",
        ),
        get(
            replies!("HTTP/1.1 307 M\r\nLocation: //PEER/y\r\n\r\n", FINE),
            "GET /y",
        ),
        get(
            replies!("HTTP/1.1 308 M\r\nLocation: ?z\r\n\r\n", FINE),
            "GET /a/b?z",
        ),
        get(
            replies!("HTTP/1.1 304 M\r\nLocation: /x\r\n\r\n"),
            "status: 304",
        ),
        get(
            replies!("HTTP/1.1 302 M\r\nContent-Length: 1\r\n\r\nx"),
            "status: 302",
        ),
        get(replies!(AGAIN, AGAIN, AGAIN, AGAIN, FINE), "status: 200"),
        get(
            replies!(AGAIN, AGAIN, AGAIN, AGAIN, AGAIN),
            "Err(LimitExceeded)",
        ),
        // Each target is checked again.
        get(
            replies!("HTTP/1.1 302 M\r\nLocation: http://other.test:PORT/\r\n\r\n"),
            "Err(Denied)",
        ),
        get(
            replies!("HTTP/1.1 302 M\r\nLocation: http://elsewhere.test:PORT/\r\n\r\n"),
            "Err(Denied)",
        ),
        get(
            replies!("HTTP/1.1 302 M\r\nLocation: http://192.0.2.1/\r\n\r\n"),
            "Err(Denied)",
        ),
        get(
            replies!("HTTP/1.1 302 M\r\nLocation: https://PEER/\r\n\r\n"),
            "Err(Denied)",
        ),
        get(
            replies!("HTTP/1.1 302 M\r\nLocation: file:///x\r\n\r\n"),
            "Err(Denied)",
        ),
        get(
            replies!("HTTP/1.1 302 M\r\nLocation: \r\n\r\n"),
            "Err(Protocol)",
        ),
        get(
            replies!("HTTP/1.1 302 M\r\nLocation: /a\r\nLocation: /b\r\n\r\n"),
            "Err(Protocol)",
        ),
    ]
}

/// One stock build serves all cases, which run side by side.
#[test]
fn names_and_requests_do_the_same_as_in_run() {
    let packaged = Packaged::new();
    let source = Path::new("tests/fixtures/network/client.tes");
    let built = Built::new(&packaged, "client", source);
    built.compare(&[lookups(), requests(), answers()].concat(), &CLIENT_FLAGS);

    let without = |missing: &str| -> Vec<_> {
        let kept = CLIENT_FLAGS
            .iter()
            .filter(|flag| !flag.starts_with(missing));
        kept.copied().collect()
    };
    let by_name = "http://fixture.test:PORT/";
    let get = |url, peer, shows| client("get", url, 8, peer, shows);
    let fine: Peer = |_, server| answer(&server, &[FINE]);
    // The program starts without a grant for names. Only a name needs it.
    let denied = [
        get(by_name, nobody, "Err(Denied)"),
        get("http://PEER/", fine, "status: 200"),
        client("resolve", "fixture.test", 1, nobody, "Err(Denied)"),
    ];
    built.compare(&denied, &without("--net-resolve"));
    let denied = [
        get(by_name, nobody, "Err(Denied)"),
        get("http://PEER/", nobody, "Err(Denied)"),
    ];
    built.compare(&denied, &without("--net-connect"));
    let unknown = get(by_name, nobody, "Err(NotFound)");
    built.compare(slice::from_ref(&unknown), &without("--net-host"));
    // Without a transport, nothing runs, and the input is not looked at.
    let unread = Case {
        input: "not JSON".into(),
        ..get("", nobody, "missing_provider")
    };
    built.compare(slice::from_ref(&unread), &without("--network"));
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

/// The example package answers a request, and stops at its deadline.
#[test]
fn the_http_service_answers() {
    let packaged = Packaged::new();
    // The entry is not that of the package, so it needs a folder of its own.
    let folder = tempfile::tempdir().unwrap();
    for file in ["worker.tes", "service.tes"] {
        let source = Path::new("examples/packages/http-service/src").join(file);
        fs::copy(source, folder.path().join(file)).unwrap();
    }
    let built = Built::new(&packaged, "http-service", &folder.path().join("worker.tes"));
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
        "use std.net (connect, listen, resolve)
use std.http (get)
said(result) ←
  match result
    Ok(_) → \"fine\"
    Err(error) → f\"{error}\"
main(listens, connects, names, urls) : Seq String × Seq String × Seq String × Seq String → Seq String ←
  concat([map(at ↦ said(listen(at)), listens), map(at ↦ said(connect(at)), connects),
    map(name ↦ said(resolve(name, 7)), names), map(url ↦ said(get(url, 1)), urls)])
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
             {{ scheme = \"https\", host = \"example.org\", endpoint = \"192.0.2.1:443\" }}]\n\
             net_resolve = [{{ host = \"allowed.test\", port = 7 }}, \
             {{ host = \"allowed.test\", port = {} }}]\n",
            allowed.port()
        ),
    )
    .unwrap();
    let built = Built::new(&packaged, "limits", folder.path());
    let listener = TcpListener::bind(allowed).unwrap();
    let flags: Vec<_> = [allowed, refused]
        .iter()
        .flat_map(|at| {
            let ip = at.ip();
            [
                format!("--net-listen={at}"),
                format!("--net-connect=tcp,{ip},{at}"),
                format!("--net-connect=http,allowed.test,{at}"),
            ]
        })
        .chain(["allowed.test", "refused.test"].iter().flat_map(|name| {
            let port = allowed.port();
            [
                format!("--net-host={name},{host}"),
                format!("--net-resolve={name},7"),
                format!("--net-resolve={name},{port}"),
            ]
        }))
        .chain(["--network".to_owned()])
        .collect();
    let flags: Vec<_> = flags.iter().map(String::as_str).collect();
    let case = Case {
        input: json!([
            [allowed, refused],
            [allowed, refused],
            ["allowed.test", "refused.test"],
            // The package does not allow this connection over HTTP.
            [format!("http://allowed.test:{}/", allowed.port())]
        ])
        .to_string(),
        peer: nobody,
        // The address is in use here, so only a permitted `listen` gets that far.
        shows: "[\"Unavailable\", \"Denied\", \"fine\", \"Denied\", \"fine\", \"Denied\", \"Denied\"]",
        quick: false,
    };
    built.compare(&[case], &flags);
    drop(listener);
}

/// Whether a program has functions of the code for host names, and the size of
/// its constants. Those of Unicode are 80 KB or more and have no names.
fn names_and_constants(binary: &Path) -> (bool, u64) {
    use object::{Object, ObjectSection, ObjectSymbol};
    let bytes = fs::read(binary).unwrap();
    let file = object::File::parse(&*bytes).unwrap();
    let symbols: Vec<_> = file
        .symbols()
        .filter_map(|symbol| symbol.name().ok())
        .collect();
    assert!(symbols.len() > 500, "the test needs symbols");
    // The compiler can make a function of `std` for one of these crates. Such a
    // name ends in the crate.
    let own = |symbol: &str, name: &str| {
        let rest = symbol.split_once(name).map(|(_, rest)| rest);
        rest.is_some_and(|rest| !rest.is_empty())
    };
    let crates = ["_3url", "_4idna", "_14icu_normalizer", "14network_client"];
    let found = crates.map(|name| symbols.iter().any(|symbol| own(symbol, name)));
    assert!(found == [found[0]; 4], "{found:?}");
    let constants = file
        .sections()
        .filter(|section| section.name().is_ok_and(|name| name.contains("rodata")));
    (found[0], constants.map(|section| section.size()).sum())
}

/// Programs without sockets, without HTTP, or without host names and requests
/// have none of that code, with either linker.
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
    let resolve = "use std.net (resolve)
main(host) : String → Result (Seq String) IOError ← resolve(host, 80)
";
    let get = include_str!("fixtures/network/get.tes");
    // The size of the constants, and whether those of Unicode are among them.
    let mut constants: Vec<(String, bool, u64)> = Vec::new();
    let has = |binary: &Path, text: &str| {
        let bytes = fs::read(binary).unwrap();
        bytes.windows(text.len()).any(|at| at == text.as_bytes())
    };
    for (name, body, sockets, http, names) in [
        ("print", print, false, false, false),
        ("tasks", tasks, false, false, false),
        ("tcp", tcp, true, false, false),
        ("serve", serve, true, true, false),
        ("resolve", resolve, true, false, true),
        ("get", get, true, true, true),
    ] {
        let mut program = packaged.program(name, body);
        // Without the flag, the build chooses by the effects of the program.
        program.effects = name != "serve";
        for (backend, linker) in packaged::backends()
            .into_iter()
            .flat_map(|backend| [(backend, "system"), (backend, "builtin")])
        {
            program.flags = match linker {
                "system" => &["--linker", "system", "--symbols"],
                _ => &["--linker", "builtin", "--symbols"],
            };
            let (built, binary) = packaged.build(&program, backend);
            assert!(built.status.success(), "{name} {backend}: {built:?}");
            // A flag, and a text from the code that reads a request.
            let found = (
                has(&binary, "--net-listen"),
                has(&binary, "transfer-encoding"),
            );
            assert_eq!(found, (sockets, http), "{name} {backend} {linker}");
            let (found, size) = names_and_constants(&binary);
            assert_eq!(found, names, "{name} {backend} {linker}");
            constants.push((format!("{name} {backend} {linker}"), names, size));
            fs::remove_file(binary).unwrap();
        }
    }
    let with = constants.iter().filter(|(_, names, _)| *names);
    let least = with.map(|(_, _, size)| size).min().unwrap();
    for (program, _, size) in constants.iter().filter(|(_, names, _)| !names) {
        assert!(size + 50_000 < *least, "{program}: {constants:?}");
    }
}

/// A package that has no launcher for sockets is refused, and still builds
/// everything else.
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
    refuse("network/get.tes", "native-network-v1");
    program.source = Path::new("tests/fixtures/native-coverage/task-deadlines.tes").into();
    for backend in packaged::backends() {
        let (built, _) = packaged.build(&program, backend);
        assert!(built.status.success(), "{backend}: {built:?}");
    }
}

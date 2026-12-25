//! Other tasks run while one waits for a socket, in `tessera run`, in a stock
//! build and in packaged ones. The other side of each connection acts only after
//! a line that the program prints while it waits.
#![cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]
#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, Program, distribution::llvm_helper, limited};
use std::{
    collections::VecDeque,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::Path,
    process::{self, Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicU8, Ordering::Relaxed},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use tessera::modules::{
    ConnectTarget, EffectBindings, EffectGrants, LoopbackTransport, NetworkListener, NetworkScheme,
    NetworkStream, NetworkTransport, Project, ResolveTarget, StreamProvider,
};

const PROGRAM: &str = "tests/fixtures/network/waits.tes";
const MIB: usize = 1024 * 1024;
/// Longer than any wait here, so that a test fails instead of hanging.
const PATIENCE: Duration = Duration::from_secs(20);

#[derive(Clone, Copy)]
enum Engine<'a> {
    Interpreter,
    Built(&'a Path),
}

/// The lines of a running program.
struct Lines {
    next: mpsc::Receiver<String>,
    /// Lines that came while the peer waited for something else.
    early: VecDeque<String>,
    seen: Vec<String>,
}

impl Lines {
    fn new(next: mpsc::Receiver<String>) -> Self {
        let (early, seen) = (VecDeque::new(), Vec::new());
        Self { next, early, seen }
    }

    fn next(&mut self) -> Result<String, mpsc::RecvTimeoutError> {
        let early = self.early.pop_front();
        early.map_or_else(|| self.next.recv_timeout(PATIENCE), Ok)
    }

    /// The next connection of the program. If it ends without one, the test
    /// fails here, and the program has said why.
    fn accept(&mut self, listener: &TcpListener) -> TcpStream {
        listener.set_nonblocking(true).unwrap();
        let start = Instant::now();
        loop {
            // Look for a connection once more after the program has ended.
            let ended = loop {
                match self.next.try_recv() {
                    Ok(line) => self.early.push_back(line),
                    Err(error) => break error == mpsc::TryRecvError::Disconnected,
                }
            };
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    return patient(stream);
                }
                Err(error) => assert_eq!(error.kind(), io::ErrorKind::WouldBlock, "{error}"),
            }
            let lines = (&self.seen, &self.early);
            assert!(!ended, "the program ended without a connection: {lines:?}");
            assert!(start.elapsed() < PATIENCE, "no connection: {lines:?}");
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn wait_for(&mut self, line: &str) {
        while self.seen.last().is_none_or(|last| last != line) {
            let next = self.next();
            self.seen
                .push(next.unwrap_or_else(|_| panic!("no {line:?} after {:?}", self.seen)));
        }
    }

    fn end(mut self) -> String {
        loop {
            match self.next() {
                Ok(line) => self.seen.push(line),
                Err(mpsc::RecvTimeoutError::Disconnected) => return self.seen.join(" / "),
                Err(mpsc::RecvTimeoutError::Timeout) => panic!("no end after {:?}", self.seen),
            }
        }
    }
}

struct Printed {
    lines: mpsc::Sender<String>,
    rest: Vec<u8>,
}

impl Write for Printed {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.rest.extend(bytes);
        while let Some(end) = self.rest.iter().position(|&byte| byte == b'\n') {
            let line: Vec<_> = self.rest.drain(..=end).collect();
            let line = String::from_utf8(line).unwrap().trim_end().to_owned();
            self.lines.send(line).ok();
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A program that starts holds copies of the sockets of this process for a
/// moment. An address that was free would then be in use.
static STARTING: Mutex<()> = Mutex::new(());

/// A free address for the program to bind later.
fn address() -> SocketAddr {
    let _alone = STARTING.lock().unwrap();
    listener().local_addr().unwrap()
}

/// Each call has an IP address of its own, because a connection of another
/// process can take the port of 127.0.0.1 in the meantime.
fn listener() -> TcpListener {
    static CALLS: AtomicU8 = AtomicU8::new(1);
    let [.., high, low] = process::id().to_be_bytes();
    let call = CALLS.fetch_add(1, Relaxed);
    assert!((1..255).contains(&call));
    TcpListener::bind((Ipv4Addr::new(127, high, low, call), 0)).unwrap()
}

/// Run a scenario with `peer` on the other side.
fn check(
    engine: Engine,
    scenario: &str,
    owner: bool,
    peer: impl Fn(&mut Lines, SocketAddr),
    expected: &str,
) {
    check_at(address(), engine, scenario, owner, peer, expected);
}

fn check_at(
    address: SocketAddr,
    engine: Engine,
    scenario: &str,
    owner: bool,
    peer: impl Fn(&mut Lines, SocketAddr),
    expected: &str,
) {
    let input = serde_json::json!([scenario, owner, address.to_string()]).to_string();
    let (sender, next) = mpsc::channel();
    let printed = Printed {
        lines: sender,
        rest: Vec::new(),
    };
    thread::scope(|scope| {
        scope.spawn(move || match engine {
            Engine::Interpreter => interpret(&input, address, printed),
            Engine::Built(binary) => run_built(binary, &input, address, printed),
        });
        let mut lines = Lines::new(next);
        peer(&mut lines, address);
        assert_eq!(lines.end(), expected, "{scenario}, owner {owner}");
    });
}

fn target(endpoint: SocketAddr) -> ConnectTarget {
    ConnectTarget {
        scheme: NetworkScheme::Http,
        ..ConnectTarget::tcp(endpoint)
    }
}

fn interpret(input: &str, address: SocketAddr, printed: Printed) {
    let linked = Project::load(PROGRAM).unwrap().link().unwrap();
    let plan = linked.scalar_plan().unwrap();
    let grants = EffectGrants::default()
        .stdout()
        .monotonic_clock()
        .timer()
        .net_listen(address)
        .net_connect(ConnectTarget::tcp(address))
        .net_connect(target(address));
    let mut transport = LoopbackTransport::default();
    let mut provider = StreamProvider::new(Some(printed)).with_system_clock();
    let mut bindings =
        EffectBindings::new(&mut provider, &grants, &grants, &grants).with_network(&mut transport);
    plan.run_entry(input, false, &mut bindings).unwrap();
}

fn run_built(binary: &Path, input: &str, address: SocketAddr, printed: Printed) {
    let flags = [
        "--clock-monotonic".into(),
        "--timer".into(),
        format!("--net-connect=http,{},{address}", address.ip()),
        format!("--net-connect=tcp,{},{address}", address.ip()),
    ];
    launch(binary, input, address, &flags, printed);
}

fn launch(binary: &Path, input: &str, address: SocketAddr, flags: &[String], mut printed: Printed) {
    let mut command = limited(binary);
    command
        .args(["--stdout", "--network"])
        .arg(format!("--net-listen={address}"))
        .args(flags)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let mut child = {
        let _alone = STARTING.lock().unwrap();
        command.spawn().unwrap()
    };
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).unwrap();
    drop(stdin);
    let output = BufReader::new(child.stdout.take().unwrap());
    // The last line is the result, which is always `()`.
    for line in output.lines().map(Result::unwrap) {
        if line != "⟨result: ()⟩" {
            writeln!(printed, "{line}").unwrap();
        }
    }
    assert!(child.wait().unwrap().success());
}

fn dial(address: SocketAddr) -> TcpStream {
    patient(TcpStream::connect(address).unwrap())
}

/// No read or write of a peer waits forever.
fn patient(stream: TcpStream) -> TcpStream {
    stream.set_read_timeout(Some(PATIENCE)).unwrap();
    stream.set_write_timeout(Some(PATIENCE)).unwrap();
    stream
}

fn rest(mut stream: &TcpStream) -> Vec<u8> {
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).unwrap();
    bytes
}

fn others_run_during_accept_and_read(engine: Engine) {
    let peer = |lines: &mut Lines, address| {
        lines.wait_for("waiting for accept");
        let mut stream = dial(address);
        lines.wait_for("waiting for read");
        stream.write_all(b"hello").unwrap();
        assert_eq!(rest(&stream), b"hello");
    };
    for owner in [false, true] {
        let expected = "waiting for accept / waiting for read / Ok(5)";
        check(engine, "echo", owner, peer, expected);
    }
}

fn others_run_during_a_write(engine: Engine) {
    let peer = |lines: &mut Lines, address| {
        lines.wait_for("waiting for accept");
        let stream = dial(address);
        lines.wait_for("waiting for write");
        let bytes = rest(&stream);
        assert_eq!(bytes.len(), 8 * MIB);
        assert!(bytes.chunks(16).all(|chunk| chunk == b"0123456789abcdef"));
    };
    for owner in [false, true] {
        let expected = "waiting for accept / waiting for write / Ok(8)";
        check(engine, "send", owner, peer, expected);
    }
}

fn others_run_during_an_http_exchange(engine: Engine) {
    let peer = |lines: &mut Lines, address| {
        lines.wait_for("waiting for accept");
        let mut stream = dial(address);
        lines.wait_for("waiting for receive");
        // The head and the body arrive in pieces.
        for piece in [
            "POST / HT",
            "TP/1.1\r\nHost: x\r\nContent-",
            "Length: 4\r\n\r\nab",
            "cd",
        ] {
            stream.write_all(piece.as_bytes()).unwrap();
            thread::sleep(Duration::from_millis(5));
        }
        let reply = rest(&stream);
        assert!(reply.starts_with(b"HTTP/1.1 200 "));
        assert!(reply.ends_with(b"\r\n\r\n") || reply.len() > MIB);
        assert!(reply[reply.len() - MIB..].starts_with(b"0123456789abcdef"));
    };
    for owner in [false, true] {
        let expected = "waiting for accept / waiting for receive / POST 4 / Ok(200)";
        check(engine, "reply", owner, peer, expected);
    }
}

/// The server answers only when all four requests have arrived.
fn requests_overlap(engine: Engine) {
    let listener = listener();
    let address = listener.local_addr().unwrap();
    let peer = |lines: &mut Lines, _| {
        let mut waiting = Vec::new();
        for _ in 0..4 {
            let mut stream = lines.accept(&listener);
            let mut request = [0; 1024];
            let count = stream.read(&mut request).unwrap();
            let request = std::str::from_utf8(&request[..count]).unwrap();
            let size: usize = request["GET /".len()..][..1].parse().unwrap();
            waiting.push((stream, size));
        }
        for (mut stream, size) in waiting.into_iter().rev() {
            let body = "x".repeat(size);
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\n{body}"
            )
            .unwrap();
        }
    };
    check_at(address, engine, "fetch", false, peer, "[1, 2, 3, 4]");
}

/// A server that reads a request and never answers. The connection must close
/// soon after this line, although the program goes on for longer. Before that,
/// the program makes some `other` connections.
fn silent_server(engine: Engine, scenario: &str, other: usize, line: &str, expected: &str) {
    let listener = listener();
    let address = listener.local_addr().unwrap();
    let peer = |lines: &mut Lines, _| {
        let _others: Vec<_> = (0..other).map(|_| lines.accept(&listener)).collect();
        let stream = lines.accept(&listener);
        lines.wait_for(line);
        let start = Instant::now();
        assert!(rest(&stream).starts_with(b"GET /1 HTTP/1.1\r\n"));
        assert!(start.elapsed() < Duration::from_secs(1));
    };
    check_at(address, engine, scenario, false, peer, expected);
}

fn a_deadline_ends_a_request(engine: Engine) {
    silent_server(engine, "cut fetch", 0, "timed out true", "timed out true");
}

fn a_cancelled_request_closes_its_connection_at_once(engine: Engine) {
    let expected = "timed out true / release";
    silent_server(engine, "release after fetch", 1, "release", expected);
}

fn a_deadline_ends_a_wait(engine: Engine) {
    let peer = |lines: &mut Lines, address| {
        lines.wait_for("waiting for accept");
        let stream = dial(address);
        let start = Instant::now();
        lines.wait_for("timed out true");
        assert!(
            start.elapsed() < Duration::from_millis(1500),
            "2 s is the limit of a read"
        );
        drop(rest(&stream));
    };
    let expected = "waiting for accept / waiting for read / timed out true / the address is free";
    check(engine, "cut read", true, peer, expected);
    let expected = "waiting for accept / waiting for write / timed out true / the address is free";
    check(engine, "cut write", true, peer, expected);
}

/// After a cancelled read, the connection is still good. A message that was
/// sent in part closes it, so nothing can follow the part.
fn a_release_can_use_the_connection(engine: Engine) {
    let peer = |lines: &mut Lines, address| {
        lines.wait_for("waiting for accept");
        let stream = dial(address);
        lines.wait_for("release");
        assert_eq!(rest(&stream), b"bye");
    };
    let expected = "waiting for accept / waiting for read / timed out true / \
                    the address is in use / release / Ok(())";
    check(engine, "release after read", true, peer, expected);

    let peer = |lines: &mut Lines, address| {
        lines.wait_for("waiting for accept");
        let stream = dial(address);
        lines.wait_for("release");
        assert_eq!(rest(&stream), b"bye");
    };
    let expected = "waiting for accept / waiting for read / release / Ok(()) / timed out true";
    check(engine, "release after a limit", true, peer, expected);

    let peer = |lines: &mut Lines, address| {
        lines.wait_for("waiting for accept");
        let stream = dial(address);
        lines.wait_for("release");
        let bytes = rest(&stream);
        assert!(bytes.len() < 8 * MIB);
        assert!(!bytes.ends_with(b"bye"));
    };
    let expected = "waiting for accept / waiting for write / timed out true / \
                    the address is in use / release / Err(NotFound)";
    check(engine, "release after write", true, peer, expected);
}

/// The same if the write waited in a scope inside the bracket, whose end must
/// not forget the part. Such a task has ended when the join returns (bn-79tl9).
fn nothing_follows_a_part_that_a_scope_sent(engine: Engine) {
    let peer = |lines: &mut Lines, address| {
        lines.wait_for("waiting for accept");
        let stream = dial(address);
        lines.wait_for("release");
        let bytes = rest(&stream);
        assert!(bytes.len() < 8 * MIB);
        assert!(!bytes.ends_with(b"bye"));
    };
    let expected = "waiting for accept / write in a scope / release / Err(NotFound) / \
                    timed out true / the address is free";
    let scenario = "release after write in a scope";
    check(engine, scenario, true, peer, expected);
}

/// The connection does not stay open until the release has ended.
fn a_cancelled_receive_closes_its_connection_at_once(engine: Engine) {
    let peer = |lines: &mut Lines, address| {
        lines.wait_for("waiting for accept");
        let stream = dial(address);
        lines.wait_for("release");
        let start = Instant::now();
        assert!(rest(&stream).is_empty());
        assert!(start.elapsed() < Duration::from_secs(1));
    };
    let expected = "waiting for accept / waiting for receive / timed out true / \
                    the address is in use / release";
    check(engine, "release after receive", true, peer, expected);
}

/// A task whose reads never wait cannot be cancelled in one. After the deadline
/// they fail instead.
fn a_deadline_ends_reads_that_never_wait(engine: Engine) {
    let peer = |lines: &mut Lines, address| {
        lines.wait_for("waiting for accept");
        let mut stream = dial(address);
        let start = Instant::now();
        while stream.write_all(&[b'x'; 4096]).is_ok() {
            assert!(start.elapsed() < Duration::from_secs(8), "it reads on");
        }
    };
    let expected = "waiting for accept / reading / TimedOut / Ok(0) / timed out true / \
                    the address is free";
    check(engine, "cut steady", true, peer, expected);
}

/// The deadline of a join is one for the task that is joined.
fn a_join_does_not_time_out_the_calls_of_others(engine: Engine) {
    let peer = |lines: &mut Lines, address| {
        lines.wait_for("waiting for accept");
        let mut stream = dial(address);
        stream.write_all(b"hello").unwrap();
        lines.wait_for("Ok(5)");
    };
    let expected = "waiting for accept / work / Ok(5) / timed out true";
    check(engine, "beside a join", true, peer, expected);
}

/// A scope forgets tasks that have ended, and starts others, while one waits
/// that nothing joins.
fn tasks_start_beside_a_wait(engine: Engine) {
    let peer = |lines: &mut Lines, address| {
        lines.wait_for("started 300");
        let mut stream = dial(address);
        lines.wait_for("waiting for read");
        // Meanwhile the owner starts more tasks.
        thread::sleep(Duration::from_millis(100));
        stream.write_all(b"hello").unwrap();
        assert_eq!(rest(&stream), b"hello");
    };
    let expected = "waiting for accept / started 300 / waiting for read / Ok(5)";
    check(engine, "start beside", true, peer, expected);
}

/// The scope forgets others while a task was cancelled at its socket, and while
/// it still releases its connection.
fn tasks_start_after_a_cancelled_wait(engine: Engine) {
    let expected = "waiting for accept / started 300 / cancelled true 300 / the address is free";
    check(engine, "start after accept", true, |_, _| {}, expected);
    let peer = |lines: &mut Lines, address| {
        lines.wait_for("waiting for accept");
        let stream = dial(address);
        assert_eq!(rest(&stream), b"bye");
    };
    let expected = "waiting for accept / waiting for read / release / started 300 / Ok(()) / \
                    cancelled true 300 / the address is free";
    check(engine, "start in a release", true, peer, expected);
}

/// An embedder may return an ordinary stream of the standard library, which
/// blocks. It keeps its limit.
#[test]
fn a_blocking_stream_times_out() {
    struct Plain;
    impl NetworkTransport for Plain {
        fn resolve(
            &mut self,
            _: &ResolveTarget,
            _: &mut [SocketAddr],
            _: Duration,
        ) -> io::Result<usize> {
            unreachable!()
        }

        fn connect(
            &mut self,
            target: &ConnectTarget,
            timeout: Duration,
        ) -> io::Result<Box<dyn NetworkStream>> {
            let stream = TcpStream::connect_timeout(&target.endpoint, timeout)?;
            Ok(Box::new(stream))
        }

        fn listen(&mut self, _: SocketAddr, _: Duration) -> io::Result<Box<dyn NetworkListener>> {
            unreachable!()
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (sender, result) = mpsc::channel();
    thread::spawn(move || {
        let linked = Project::load("tests/fixtures/network/read-silent.tes");
        let linked = linked.unwrap().link().unwrap();
        let grants = EffectGrants::default().net_connect(ConnectTarget::tcp(address));
        let mut transport = Plain;
        let mut provider = StreamProvider::new(None::<Vec<u8>>);
        let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants)
            .with_network(&mut transport);
        let input = serde_json::json!([address.to_string()]).to_string();
        let plan = linked.scalar_plan().unwrap();
        let failure = plan.run_entry(&input, false, &mut bindings).unwrap_err();
        sender.send(failure.message).unwrap();
    });
    let message = result.recv_timeout(PATIENCE).expect("the read has a limit");
    assert_eq!(message, "entry returned Err(TimedOut)");
}

fn a_stop_ends_a_wait_to_receive(engine: Engine) {
    for owner in [false, true] {
        let peer = |_: &mut Lines, _| {};
        check(
            engine,
            "stop accept",
            owner,
            peer,
            "stop during a connection / stopped",
        );
    }
}

fn a_stop_does_not_cut_a_message(engine: Engine) {
    for owner in [false, true] {
        let peer = |lines: &mut Lines, address| {
            lines.wait_for("waiting for accept");
            let stream = dial(address);
            lines.wait_for("stop during write");
            // Longer than it takes to end the wait.
            thread::sleep(Duration::from_millis(50));
            let bytes = rest(&stream);
            assert_eq!(bytes.len() % MIB, 0, "part of a message");
            assert!(!bytes.is_empty());
        };
        let expected = "waiting for accept / stop during write / Ok(8) / stopped / Ok(0)";
        check(engine, "stop write", owner, peer, expected);
    }
}

/// A task that can always run does not keep others from their sockets.
fn a_busy_task_does_not_starve_sockets(engine: Engine) {
    let peer = |lines: &mut Lines, address| {
        lines.wait_for("waiting for accept");
        let mut stream = dial(address);
        let start = Instant::now();
        lines.wait_for("waiting for read");
        stream.write_all(b"hello").unwrap();
        assert_eq!(rest(&stream), b"hello");
        // Otherwise each wait ends after 2 s, when what has arrived counts.
        assert!(start.elapsed() < Duration::from_millis(1500));
    };
    let expected = "waiting for accept / waiting for read / Ok(5)";
    check(engine, "spin", true, peer, expected);
}

/// While one task works, a sleep ends and the peer answers three others, the
/// last one first. The tasks still go on in their order. The sleep comes first,
/// because sockets are only looked at when nothing can run.
fn sockets_that_are_ready_together_keep_their_order(engine: Engine) {
    let listener = listener();
    let address = listener.local_addr().unwrap();
    let peer = |lines: &mut Lines, _| {
        let mut streams = Vec::new();
        for n in b'1'..=b'3' {
            let mut stream = lines.accept(&listener);
            let mut name = [0];
            stream.read_exact(&mut name).unwrap();
            assert_eq!(name, [n]);
            streams.push(stream);
        }
        lines.wait_for("work");
        for stream in streams.iter_mut().rev() {
            stream.write_all(b"x").unwrap();
        }
        lines.wait_for("task 3");
    };
    let expected = "work / nap / task 1 / task 2 / task 3";
    check_at(address, engine, "order", false, peer, expected);
}

/// The scheduler needs a clock for the limit of an operation. The program need
/// not have one.
#[test]
fn others_run_without_a_clock() {
    let source = Path::new("tests/fixtures/network/waits-without-clock.tes");
    let without_clock = |run: &(dyn Fn(&str, SocketAddr, Printed) + Sync)| {
        let address = address();
        let (sender, next) = mpsc::channel();
        let printed = Printed {
            lines: sender,
            rest: Vec::new(),
        };
        let input = serde_json::json!([address.to_string()]).to_string();
        thread::scope(|scope| {
            scope.spawn(|| run(&input, address, printed));
            let mut lines = Lines::new(next);
            lines.wait_for("others run");
            let _stream = dial(address);
            assert_eq!(lines.end(), "others run / accepted");
        });
    };
    without_clock(&|input, address, printed| {
        let linked = Project::load(source).unwrap().link().unwrap();
        let grants = EffectGrants::default().stdout().net_listen(address);
        let mut transport = LoopbackTransport::default();
        let mut provider = StreamProvider::new(Some(printed));
        let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants)
            .with_network(&mut transport);
        let plan = linked.scalar_plan().unwrap();
        plan.run_entry(input, false, &mut bindings).unwrap();
    });
    let packaged = Packaged::new();
    for backend in ["rust"].into_iter().chain(llvm_helper::backends()) {
        let binary = build(&packaged, "without-clock", source, "main", backend);
        without_clock(&|input, address, printed| launch(&binary, input, address, &[], printed));
    }
}

fn build(
    packaged: &Packaged,
    name: &str,
    source: &Path,
    entry: &str,
    backend: &'static str,
) -> std::path::PathBuf {
    let program = Program {
        name,
        source: source.to_owned(),
        only: Some(entry),
        stock: true,
        fusion: false,
        effects: true,
        flags: &[],
        grants: &[],
    };
    let (output, binary) = packaged.build(&program, backend);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{backend}: {errors}");
    binary
}

/// A signal ends a wait to read. If the data came at the same moment, the body
/// or its release still gets it. If both were there before the read, the body
/// does not read, and its release gets the data.
#[test]
fn a_signal_that_comes_with_data_loses_nothing() {
    let source = Path::new("tests/fixtures/network/signal-with-data.tes");
    let packaged = Packaged::new();
    let mut programs = Vec::new();
    for backend in ["rust"].into_iter().chain(llvm_helper::backends()) {
        let binary = build(&packaged, "with-data", source, "main", backend);
        programs.push(binary);
    }
    for (child, works) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut seen: Vec<String> = Vec::new();
        for binary in &programs {
            let address = address();
            let mut command = Command::new(binary);
            command
                .args(["--stdout", "--network", "--clock-monotonic"])
                .arg(format!("--net-listen={address}"))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped());
            let mut program = {
                let _alone = STARTING.lock().unwrap();
                command.spawn().unwrap()
            };
            let mut stdin = program.stdin.take().unwrap();
            let input = serde_json::json!([child, works, address.to_string()]).to_string();
            stdin.write_all(input.as_bytes()).unwrap();
            drop(stdin);
            let start = Instant::now();
            let mut stream = loop {
                match TcpStream::connect(address) {
                    Ok(stream) => break stream,
                    Err(error) => assert!(start.elapsed() < PATIENCE, "{error}"),
                }
                thread::sleep(Duration::from_millis(1));
            };
            let mut output = BufReader::new(program.stdout.take().unwrap());
            let mut lines = String::new();
            output.read_line(&mut lines).unwrap();
            assert_eq!(lines, "reading\n");
            if !works {
                thread::sleep(Duration::from_millis(50)); // Now it waits.
            }
            let send = |signal| {
                let sent = unsafe { libc::kill(program.id() as i32, signal) };
                assert_eq!(sent, 0);
            };
            send(libc::SIGSTOP);
            stream.write_all(b"hello").unwrap();
            stream.shutdown(std::net::Shutdown::Write).unwrap();
            send(libc::SIGTERM);
            send(libc::SIGCONT);
            output.read_to_string(&mut lines).unwrap();
            let status = program.wait().unwrap();
            let signal = std::os::unix::process::ExitStatusExt::signal(&status);
            assert_eq!(signal, Some(libc::SIGTERM), "{lines}");
            assert_eq!(lines.matches(" got 5\n").count(), 1, "{lines}");
            assert!(!lines.contains("went on"), "{lines}");
            seen.push(lines);
        }
        assert!(seen.iter().all(|lines| *lines == seen[0]), "{seen:?}");
    }
}

/// The connection closes at the signal, and not when the server answers.
#[test]
fn a_signal_ends_a_request() {
    let source = Path::new("tests/fixtures/network/signal-in-request.tes");
    let packaged = Packaged::new();
    for backend in ["rust"].into_iter().chain(llvm_helper::backends()) {
        let binary = build(&packaged, "in-request", source, "main", backend);
        let listener = listener();
        let address = listener.local_addr().unwrap();
        // Only the program itself may get the signal.
        let mut command = Command::new(binary);
        command
            .args(["--stdout", "--network"])
            .arg(format!("--net-connect=http,{},{address}", address.ip()))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut program = {
            let _alone = STARTING.lock().unwrap();
            command.spawn().unwrap()
        };
        let mut stdin = program.stdin.take().unwrap();
        let input = serde_json::json!([address.to_string()]).to_string();
        stdin.write_all(input.as_bytes()).unwrap();
        drop(stdin);
        listener.set_nonblocking(true).unwrap();
        let start = Instant::now();
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) => assert!(start.elapsed() < PATIENCE, "{backend}: {error}"),
            }
            thread::sleep(Duration::from_millis(1));
        };
        stream.set_nonblocking(false).unwrap();
        let mut stream = patient(stream);
        let mut head = [0; 14];
        stream.read_exact(&mut head).unwrap();
        assert_eq!(&head, b"GET /1 HTTP/1.");
        thread::sleep(Duration::from_millis(50)); // Now it waits.
        let start = Instant::now();
        let sent = unsafe { libc::kill(program.id() as i32, libc::SIGTERM) };
        assert_eq!(sent, 0);
        rest(&stream);
        let output = program.wait_with_output().unwrap();
        let took = start.elapsed();
        assert!(took < Duration::from_millis(1500), "{backend}: {took:?}");
        let signal = std::os::unix::process::ExitStatusExt::signal(&output.status);
        assert_eq!(signal, Some(libc::SIGTERM), "{backend}: {output:?}");
        assert_eq!(output.stdout, b"released\n", "{backend}: {output:?}");
    }
}

/// Each engine runs its scenarios in one test, because a stock build takes much
/// longer than they do.
macro_rules! scenarios {
    (packaged: $($name:ident),* $(,)?; others: $($other:ident),* $(,)?) => {
        mod interpreter {
            $(#[test]
            fn $name() {
                super::$name(super::Engine::Interpreter);
            })*
            $(#[test]
            fn $other() {
                super::$other(super::Engine::Interpreter);
            })*
        }

        #[test]
        fn a_stock_build_does_the_same() {
            let packaged = Packaged::new();
            let binary = &build(&packaged, "waits", Path::new(PROGRAM), "main", "rust");
            thread::scope(|scope| {
                $(scope.spawn(move || $name(Engine::Built(binary)));)*
                $(scope.spawn(move || $other(Engine::Built(binary)));)*
            });
        }

        #[test]
        fn packaged_builds_do_the_same() {
            let packaged = Packaged::new();
            for backend in llvm_helper::backends() {
                let binary = &build(&packaged, "waits", Path::new(PROGRAM), "packaged", backend);
                thread::scope(|scope| {
                    $(scope.spawn(move || $name(Engine::Built(binary)));)*
                });
            }
        }
    };
}

scenarios!(
    packaged:
    others_run_during_accept_and_read,
    others_run_during_a_write,
    others_run_during_an_http_exchange,
    a_deadline_ends_a_wait,
    a_busy_task_does_not_starve_sockets,
    sockets_that_are_ready_together_keep_their_order,
    a_join_does_not_time_out_the_calls_of_others,
    a_deadline_ends_reads_that_never_wait,
    a_release_can_use_the_connection,
    nothing_follows_a_part_that_a_scope_sent,
    a_cancelled_receive_closes_its_connection_at_once,
    tasks_start_beside_a_wait,
    tasks_start_after_a_cancelled_wait,
    requests_overlap,
    a_deadline_ends_a_request,
    a_cancelled_request_closes_its_connection_at_once;
    others:
    a_stop_ends_a_wait_to_receive,
    a_stop_does_not_cut_a_message,
);

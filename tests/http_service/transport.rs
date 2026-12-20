use std::{
    cell::{Cell, RefCell},
    io::{self, Cursor, Read, Write},
    net::SocketAddr,
    path::Path,
    rc::Rc,
    time::Duration,
};

use serde_json::json;
use tessera::modules::{
    ConnectTarget, EffectBindings, EffectGrants, NetworkListener, NetworkStream, NetworkTransport,
    Project, ResolveTarget, Timestamp, VirtualClock, VirtualProvider,
};

const ENDPOINT: &str = "127.0.0.1:18080";
const BUDGET_NS: u64 = 1_000_000_000;

#[derive(Default)]
struct Transcript {
    read: usize,
    writes: Vec<u8>,
    timeouts: Vec<Duration>,
    dropped: bool,
}

struct Wire {
    input: Cursor<Vec<u8>>,
    timeout_at_eof: bool,
    fail_after: Option<usize>,
    transcript: Rc<RefCell<Transcript>>,
}

impl Drop for Wire {
    fn drop(&mut self) {
        self.transcript.borrow_mut().dropped = true;
    }
}

impl Read for Wire {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let bound = buffer.len().min(11);
        let count = self.input.read(&mut buffer[..bound])?;
        self.transcript.borrow_mut().read += count;
        if count == 0 && self.timeout_at_eof {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(count)
    }
}

impl Write for Wire {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let mut transcript = self.transcript.borrow_mut();
        let left = self
            .fail_after
            .map_or(usize::MAX, |limit| limit - transcript.writes.len());
        if left == 0 {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let count = buffer.len().min(left).min(3);
        transcript.writes.extend_from_slice(&buffer[..count]);
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl NetworkStream for Wire {
    fn peer_addr(&self) -> io::Result<SocketAddr> {
        Ok(SocketAddr::from(([127, 0, 0, 1], 40000)))
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(ENDPOINT.parse().unwrap())
    }

    fn set_timeout(&mut self, timeout: Duration) -> io::Result<()> {
        self.transcript.borrow_mut().timeouts.push(timeout);
        Ok(())
    }
}

struct Listener {
    wire: Option<Wire>,
    dropped: Rc<Cell<bool>>,
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.dropped.set(true);
    }
}

impl NetworkListener for Listener {
    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(ENDPOINT.parse().unwrap())
    }

    fn accept(&mut self, timeout: Duration) -> io::Result<Box<dyn NetworkStream>> {
        assert!(timeout > Duration::ZERO && timeout <= Duration::from_nanos(BUDGET_NS));
        Ok(Box::new(self.wire.take().expect("a single accept")))
    }
}

struct Transport(Option<Listener>);

impl NetworkTransport for Transport {
    fn resolve(
        &mut self,
        _: &ResolveTarget,
        _: &mut [SocketAddr],
        _: Duration,
    ) -> io::Result<usize> {
        panic!("the service should not resolve an endpoint")
    }

    fn connect(&mut self, _: &ConnectTarget, _: Duration) -> io::Result<Box<dyn NetworkStream>> {
        panic!("the service should not open an outgoing connection")
    }

    fn listen(
        &mut self,
        address: SocketAddr,
        timeout: Duration,
    ) -> io::Result<Box<dyn NetworkListener>> {
        assert_eq!(address.to_string(), ENDPOINT);
        assert!(timeout > Duration::ZERO && timeout <= Duration::from_nanos(BUDGET_NS));
        Ok(Box::new(self.0.take().expect("a single listener")))
    }
}

fn request(size: usize, body: &str) -> Vec<u8> {
    format!("POST /document HTTP/1.1\r\nHost: localhost\r\nContent-Length: {size}\r\n\r\n{body}")
        .into_bytes()
}

fn run(
    input: Vec<u8>,
    timeout_at_eof: bool,
    fail_after: Option<usize>,
    delay_ns: u64,
) -> (String, Rc<RefCell<Transcript>>) {
    let worker = Path::new(super::PACKAGE).join("src/worker.tes");
    let linked = Project::load(worker)
        .unwrap()
        .link_entry(Some("main"), false)
        .unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let transcript = Rc::new(RefCell::new(Transcript::default()));
    let listener_closed = Rc::new(Cell::new(false));
    let mut transport = Transport(Some(Listener {
        wire: Some(Wire {
            input: Cursor::new(input),
            timeout_at_eof,
            fail_after,
            transcript: transcript.clone(),
        }),
        dropped: listener_closed.clone(),
    }));
    let mut provider =
        VirtualProvider::default().with_clock(VirtualClock::new(Timestamp::from_unix_nanos(0)));
    let grants = EffectGrants::default()
        .net_listen(ENDPOINT.parse().unwrap())
        .monotonic_clock()
        .timer();
    let mut bindings =
        EffectBindings::new(&mut provider, &grants, &grants, &grants).with_network(&mut transport);
    let input = json!([ENDPOINT, BUDGET_NS, delay_ns]).to_string();
    let output = plan.run(&input, false, &mut bindings).unwrap().0;
    assert!(listener_closed.get());
    {
        let wire = transcript.borrow();
        assert!(wire.dropped);
        assert!(!wire.timeouts.is_empty());
        assert!(
            wire.timeouts
                .iter()
                .all(|&timeout| timeout > Duration::ZERO
                    && timeout <= Duration::from_nanos(BUDGET_NS))
        );
    }
    (output, transcript)
}

#[test]
fn tessera_worker_writes_one_complete_http_response() {
    for (body, status, reason, result) in [
        ("{}", 200, "OK", "object"),
        ("{", 400, "Bad Request", "invalid JSON"),
    ] {
        let (outcome, trace) = run(request(body.len(), body), false, None, 0);
        assert_eq!(outcome, format!("⟨result: Ok(Some({status}))⟩"));
        let wire = trace.borrow();
        let response = std::str::from_utf8(&wire.writes).unwrap();
        assert!(response.starts_with(&format!("HTTP/1.1 {status} {reason}\r\n")));
        assert_eq!(response.matches("HTTP/1.1").count(), 1);
        assert!(response.ends_with(&format!("\r\n\r\n{result}")));
    }
}

#[test]
fn transport_bounds_bodies_before_handler_work() {
    let (outcome, trace) = run(request(65, ""), true, None, 0);
    assert_eq!(outcome, "⟨result: Err(LimitExceeded)⟩");
    let wire = trace.borrow();
    assert_eq!(wire.read, request(65, "").len());
    assert!(wire.writes.is_empty());

    let exact = format!("\"{}\"", "é".repeat(31));
    let (outcome, _) = run(request(exact.len(), &exact), false, None, 0);
    assert_eq!(outcome, "⟨result: Ok(Some(200))⟩");
}

#[test]
fn deadline_closes_a_withheld_body_and_a_handler_at_the_boundary() {
    let (outcome, trace) = run(request(2, ""), true, None, 0);
    assert_eq!(outcome, "⟨result: Err(TimedOut)⟩");
    assert!(trace.borrow().writes.is_empty());

    for delay in [BUDGET_NS, BUDGET_NS + 1] {
        let (outcome, trace) = run(request(2, "{}"), false, None, delay);
        assert_eq!(outcome, "⟨result: Ok(None)⟩");
        assert!(trace.borrow().writes.is_empty());
    }
}

#[test]
fn partial_response_failure_closes_without_a_second_status() {
    let (outcome, trace) = run(request(2, "{}"), false, Some(15), 0);
    assert_eq!(outcome, "⟨result: Err(BrokenPipe)⟩");
    assert_eq!(trace.borrow().writes, b"HTTP/1.1 200 OK");
}

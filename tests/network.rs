use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, VecDeque},
    fs,
    io::{self, Cursor, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener},
    rc::Rc,
    thread,
    time::Duration,
};
use tessera::{
    FailureClass,
    modules::{
        ConnectTarget, EffectBindings, EffectGrants, Linked, LoopbackTransport, NetworkListener,
        NetworkScheme, NetworkStream, NetworkTransport, OrderedPlan, Project, ResolveTarget,
        Timestamp, VirtualClock, VirtualProvider,
    },
    observe::{
        CapturePolicy, Classification, Grant::Metadata, Mode, coverage::OrderedScalarCoverage,
    },
};

const LOCAL: &str = "127.0.0.1:18080";
const OTHER: &str = "127.0.0.2:18080";
const PORT: u16 = 18080;

#[derive(Default)]
struct Transcript {
    sent: Vec<u8>,
    read: usize,
    dropped: bool,
    timeout: Option<Duration>,
}

struct Wire {
    input: Cursor<Vec<u8>>,
    local: SocketAddr,
    peer: SocketAddr,
    writes_until_error: Option<usize>,
    transcript: Rc<RefCell<Transcript>>,
}

impl Wire {
    fn new(input: impl Into<Vec<u8>>) -> Self {
        Self {
            input: Cursor::new(input.into()),
            local: LOCAL.parse().unwrap(),
            peer: LOCAL.parse().unwrap(),
            writes_until_error: None,
            transcript: Default::default(),
        }
    }
}

impl Drop for Wire {
    fn drop(&mut self) {
        self.transcript.borrow_mut().dropped = true;
    }
}

impl Read for Wire {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        // Short reads split headers, body and chunk boundaries.
        let cap = bytes.len().min(17);
        let count = self.input.read(&mut bytes[..cap])?;
        self.transcript.borrow_mut().read += count;
        Ok(count)
    }
}

impl Write for Wire {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = match self.writes_until_error.as_mut() {
            Some(0) => return Err(io::ErrorKind::BrokenPipe.into()),
            Some(left) => {
                *left -= 1;
                bytes.len().min(3)
            }
            None => bytes.len().min(3),
        };
        self.transcript
            .borrow_mut()
            .sent
            .extend_from_slice(&bytes[..count]);
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl NetworkStream for Wire {
    fn peer_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.peer)
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.local)
    }

    fn set_timeout(&mut self, timeout: Duration) -> io::Result<()> {
        assert!(!timeout.is_zero());
        self.transcript.borrow_mut().timeout = Some(timeout);
        Ok(())
    }
}

struct Listener {
    address: SocketAddr,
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
        Ok(self.address)
    }

    fn accept(&mut self, _: Duration) -> io::Result<Box<dyn NetworkStream>> {
        Ok(Box::new(self.wire.take().ok_or(io::ErrorKind::TimedOut)?))
    }
}

#[derive(Default)]
struct Transport {
    resolutions: BTreeMap<String, Vec<SocketAddr>>,
    resolved: Vec<ResolveTarget>,
    connected: Vec<ConnectTarget>,
    listened: Vec<SocketAddr>,
    client: VecDeque<Wire>,
    server: VecDeque<Listener>,
    previous_listener: Option<Rc<Cell<bool>>>,
    relisten_after_drop: Vec<bool>,
}

impl NetworkTransport for Transport {
    fn resolve(
        &mut self,
        target: &ResolveTarget,
        output: &mut [SocketAddr],
        _: Duration,
    ) -> io::Result<usize> {
        self.resolved.push(target.clone());
        let addresses = self
            .resolutions
            .get(&target.host)
            .ok_or(io::ErrorKind::NotFound)?;
        output
            .iter_mut()
            .zip(addresses)
            .for_each(|(slot, address)| *slot = *address);
        Ok(addresses.len())
    }

    fn connect(
        &mut self,
        target: &ConnectTarget,
        _: Duration,
    ) -> io::Result<Box<dyn NetworkStream>> {
        self.connected.push(target.clone());
        Ok(Box::new(
            self.client
                .pop_front()
                .ok_or(io::ErrorKind::ConnectionRefused)?,
        ))
    }

    fn listen(
        &mut self,
        endpoint: SocketAddr,
        _: Duration,
    ) -> io::Result<Box<dyn NetworkListener>> {
        self.listened.push(endpoint);
        let listener = self
            .server
            .pop_front()
            .ok_or(io::ErrorKind::AddrNotAvailable)?;
        if let Some(previous) = self.previous_listener.replace(listener.dropped.clone()) {
            self.relisten_after_drop.push(previous.get());
        }
        Ok(Box::new(listener))
    }
}

fn link(fixture: &str) -> Linked {
    Project::load(format!("tests/fixtures/network/{fixture}.tes"))
        .unwrap()
        .link()
        .unwrap()
}

fn run(
    plan: &OrderedPlan,
    args: &str,
    transport: &mut dyn NetworkTransport,
    grants: &EffectGrants,
) -> String {
    let mut provider = VirtualProvider::default();
    let mut bindings =
        EffectBindings::new(&mut provider, grants, grants, grants).with_network(transport);
    plan.run(args, false, &mut bindings).unwrap().0
}

fn target(host: &str, address: &str, scheme: NetworkScheme) -> ConnectTarget {
    ConnectTarget {
        scheme,
        host: host.into(),
        endpoint: address.parse().unwrap(),
    }
}

fn resolve_grant(host: &str) -> ResolveTarget {
    ResolveTarget {
        host: host.into(),
        port: PORT,
    }
}

fn http_grant() -> EffectGrants {
    EffectGrants::default().net_connect(target("127.0.0.1", LOCAL, NetworkScheme::Http))
}

#[test]
fn provider_support_and_three_grants_are_independent() {
    let linked = link("get");
    let plan = linked.ordered_plan().unwrap().unwrap();
    assert!(plan.explain().contains("[net.connect] [net.resolve]"));
    let catalogue = plan.primitive_plan().to_string();
    assert!(catalogue.contains("std.http.get"));
    assert!(!catalogue.contains("env.get"));
    let grants = http_grant();
    let empty = EffectGrants::default();
    let mut provider = VirtualProvider::default();
    let args = r#"["http://127.0.0.1:18080/", 0]"#;
    let mut no_network = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    let failure = plan.run(args, false, &mut no_network).unwrap_err();
    assert_eq!(failure.class, FailureClass::MissingProvider);
    assert_eq!(failure.operation.as_deref(), Some("net.connect"));

    let mut transport = Transport::default();
    for policies in [
        [&empty, &grants, &grants],
        [&grants, &empty, &grants],
        [&grants, &grants, &empty],
    ] {
        let [operator, package, delegated] = policies;
        let mut bindings = EffectBindings::new(&mut provider, operator, package, delegated)
            .with_network(&mut transport);
        assert!(
            plan.run(args, false, &mut bindings)
                .unwrap()
                .0
                .contains("Err(Denied)")
        );
    }
    assert!(transport.connected.is_empty());
}

#[test]
fn redirects_recheck_scheme_port_host_and_numeric_destination() {
    let linked = link("get");
    let plan = linked.ordered_plan().unwrap().unwrap();
    for location in [
        "https://127.0.0.1:18080/new",
        "http://127.0.0.1:18081/new",
        "http://other.test:18080/new",
        "http://127.0.0.2:18080/new",
        "file:///local",
    ] {
        let mut transport = Transport::default();
        transport.client.push_back(Wire::new(format!(
            "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\n\r\n"
        )));
        let result = run(
            &plan,
            r#"["http://127.0.0.1:18080/", 16]"#,
            &mut transport,
            &http_grant(),
        );
        assert!(result.contains("Err(Denied)"), "{location}: {result}");
        assert_eq!(transport.connected.len(), 1);
        assert!(transport.resolved.is_empty());
    }

    let mut transport = Transport::default();
    transport.client.push_back(Wire::new(
        "HTTP/1.1 307 Temporary Redirect\r\nLocation: /new\r\n\r\n",
    ));
    let second =
        Wire::new("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n0\r\n\r\n");
    let transcript = second.transcript.clone();
    transport.client.push_back(second);
    let output = run(
        &plan,
        r#"["http://127.0.0.1:18080/old", 2]"#,
        &mut transport,
        &http_grant(),
    );
    assert!(
        output.contains("status: 200") && output.contains("body: [97, 98]"),
        "{output}"
    );
    assert!(
        transcript
            .borrow()
            .sent
            .starts_with(b"GET /new HTTP/1.1\r\n")
    );
}

#[test]
fn nested_tasks_cannot_add_resolution_rights_on_a_redirect() {
    let linked = link("task-redirect");
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = http_grant()
        .net_resolve(resolve_grant("fixture.test"))
        .net_connect(target("fixture.test", LOCAL, NetworkScheme::Http));
    let mut transport = Transport::default();
    transport
        .resolutions
        .insert("fixture.test".into(), vec![LOCAL.parse().unwrap()]);
    let wire = Wire::new(
        "HTTP/1.1 302 Found\r\nLocation: http://fixture.test:18080/next\r\nContent-Length: 0\r\n\r\n",
    );
    let transcript = wire.transcript.clone();
    transport.client.push_back(wire);
    let output = run(
        &plan,
        r#"["http://127.0.0.1:18080/"]"#,
        &mut transport,
        &grants,
    );
    assert!(output.contains("Some(Some(Err(Denied)))"), "{output}");
    assert_eq!(transport.connected.len(), 1);
    assert!(transport.resolved.is_empty());
    assert!(transcript.borrow().dropped);
}

#[test]
fn deadline_cancels_pending_reply_and_scope_releases_listener_before_return() {
    let linked = link("task-socket");
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default()
        .net_listen(LOCAL.parse().unwrap())
        .timer()
        .monotonic_clock();
    let mut transport = Transport::default();
    let wire = Wire::new("POST /task HTTP/1.1\r\nHost: local\r\nContent-Length: 1\r\n\r\nx");
    let transcript = wire.transcript.clone();
    for wire in [Some(wire), None, None] {
        transport.server.push_back(Listener {
            address: LOCAL.parse().unwrap(),
            wire,
            dropped: Default::default(),
        });
    }
    let mut provider =
        VirtualProvider::default().with_clock(VirtualClock::new(Timestamp::from_unix_nanos(0)));
    let mut bindings =
        EffectBindings::new(&mut provider, &grants, &grants, &grants).with_network(&mut transport);
    let output = plan
        .run(r#"["127.0.0.1:18080"]"#, false, &mut bindings)
        .unwrap()
        .0;
    assert_eq!(output, "⟨timedOut: true, rebound: true, outer: true⟩");
    assert_eq!(transport.relisten_after_drop, [true, true]);
    assert!(transport.previous_listener.unwrap().get());
    let transcript = transcript.borrow();
    assert!(transcript.dropped);
    assert!(transcript.sent.is_empty());
    assert!(transcript.timeout.unwrap() <= Duration::from_millis(500));
}

#[test]
fn a_release_can_still_reply_after_the_deadline_of_its_group() {
    let linked = link("task-bracket");
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default()
        .net_listen(LOCAL.parse().unwrap())
        .timer()
        .stdout()
        .monotonic_clock();
    let mut transport = Transport::default();
    let wire = Wire::new("POST /task HTTP/1.1\r\nHost: local\r\nContent-Length: 1\r\n\r\nx");
    let transcript = wire.transcript.clone();
    for wire in [Some(wire), None] {
        transport.server.push_back(Listener {
            address: LOCAL.parse().unwrap(),
            wire,
            dropped: Default::default(),
        });
    }
    let mut provider =
        VirtualProvider::default().with_clock(VirtualClock::new(Timestamp::from_unix_nanos(0)));
    let mut bindings =
        EffectBindings::new(&mut provider, &grants, &grants, &grants).with_network(&mut transport);
    let output = plan
        .run(r#"["127.0.0.1:18080"]"#, false, &mut bindings)
        .unwrap()
        .0;
    // The second listener has no connection.
    assert_eq!(output, "⟨result: Err(TimedOut)⟩");
    assert_eq!(provider.stdout(), "timed out true\naccept\nreleased\n");
    assert_eq!(transport.relisten_after_drop, [true]);
    assert!(transport.previous_listener.unwrap().get());
    let transcript = transcript.borrow();
    assert!(transcript.dropped);
    assert!(transcript.sent.starts_with(b"HTTP/1.1 200"));
}

#[test]
fn a_deadline_set_by_a_release_reaches_its_sockets() {
    let linked = link("release-deadline");
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default()
        .net_listen(LOCAL.parse().unwrap())
        .timer()
        .monotonic_clock();
    let mut transport = Transport::default();
    let wire = Wire::new("POST /task HTTP/1.1\r\nHost: local\r\nContent-Length: 1\r\n\r\nx");
    let transcript = wire.transcript.clone();
    for wire in [Some(wire)] {
        transport.server.push_back(Listener {
            address: LOCAL.parse().unwrap(),
            wire,
            dropped: Default::default(),
        });
    }
    let mut provider =
        VirtualProvider::default().with_clock(VirtualClock::new(Timestamp::from_unix_nanos(0)));
    let mut bindings =
        EffectBindings::new(&mut provider, &grants, &grants, &grants).with_network(&mut transport);
    plan.run(r#"["127.0.0.1:18080"]"#, false, &mut bindings)
        .unwrap();
    let timeout = transcript.borrow().timeout.unwrap();
    assert!(timeout <= Duration::from_millis(300), "{timeout:?}");
}

#[test]
fn a_release_that_yields_does_not_lift_the_deadline_of_a_sibling() {
    let linked = link("release-sibling");
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default()
        .net_listen(LOCAL.parse().unwrap())
        .timer()
        .monotonic_clock();
    let mut transport = Transport::default();
    let wire = Wire::new("POST /task HTTP/1.1\r\nHost: local\r\nContent-Length: 1\r\n\r\nx");
    let transcript = wire.transcript.clone();
    for wire in [Some(wire)] {
        transport.server.push_back(Listener {
            address: LOCAL.parse().unwrap(),
            wire,
            dropped: Default::default(),
        });
    }
    let mut provider =
        VirtualProvider::default().with_clock(VirtualClock::new(Timestamp::from_unix_nanos(0)));
    let mut bindings =
        EffectBindings::new(&mut provider, &grants, &grants, &grants).with_network(&mut transport);
    plan.run(r#"["127.0.0.1:18080"]"#, false, &mut bindings)
        .unwrap();
    let timeout = transcript.borrow().timeout.unwrap();
    assert!(timeout <= Duration::from_millis(300), "{timeout:?}");
}

#[test]
fn resolver_and_transport_cannot_widen_the_granted_endpoint() {
    let linked = link("get");
    let plan = linked.ordered_plan().unwrap().unwrap();
    let host = "fixture.test";
    let grants = EffectGrants::default()
        .net_resolve(resolve_grant(host))
        .net_connect(target(host, LOCAL, NetworkScheme::Http));
    let args = r#"["http://fixture.test:18080/", 0]"#;
    let mut transport = Transport::default();
    transport
        .resolutions
        .insert(host.into(), vec![OTHER.parse().unwrap()]);
    assert!(run(&plan, args, &mut transport, &grants).contains("Err(Denied)"));
    assert_eq!(transport.resolved, [resolve_grant(host)]);
    assert!(transport.connected.is_empty());

    transport.resolutions.insert(
        host.into(),
        vec![OTHER.parse().unwrap(), LOCAL.parse().unwrap()],
    );
    let mut wrong_peer = Wire::new([]);
    wrong_peer.peer = OTHER.parse().unwrap();
    let transcript = wrong_peer.transcript.clone();
    transport.client.push_back(wrong_peer);
    assert!(run(&plan, args, &mut transport, &grants).contains("Err(Denied)"));
    assert_eq!(
        transport.connected,
        [target(host, LOCAL, NetworkScheme::Http)]
    );
    assert!(transcript.borrow().sent.is_empty());
    assert!(transcript.borrow().dropped);
}

#[test]
fn client_checks_header_and_body_limits_and_rejects_truncated_framing() {
    let linked = link("get");
    let plan = linked.ordered_plan().unwrap().unwrap();
    for (input, expected) in [
        (
            "HTTP/1.1 200 OK\r\nContent-Length: 9999999999\r\n\r\n",
            "LimitExceeded",
        ),
        (
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n6\r\nabcdef\r\n0\r\n\r\n",
            "LimitExceeded",
        ),
        ("HTTP/1.0 200 OK\r\n\r\nabcdef", "LimitExceeded"),
        ("HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nx", "Protocol"),
        (
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n",
            "Protocol",
        ),
    ] {
        let mut transport = Transport::default();
        transport.client.push_back(Wire::new(input));
        let output = run(
            &plan,
            r#"["http://127.0.0.1:18080/", 3]"#,
            &mut transport,
            &http_grant(),
        );
        assert!(output.contains(&format!("Err({expected})")), "{output}");
    }

    let wire = Wire::new(format!(
        "HTTP/1.1 200 OK\r\nX-Padding: {}\r\n\r\n",
        "a".repeat(16_384)
    ));
    let transcript = wire.transcript.clone();
    let mut transport = Transport::default();
    transport.client.push_back(wire);
    assert!(
        run(
            &plan,
            r#"["http://127.0.0.1:18080/", 3]"#,
            &mut transport,
            &http_grant()
        )
        .contains("Err(LimitExceeded)")
    );
    assert_eq!(transcript.borrow().read, 8192);
}

#[test]
fn http_reply_is_consumed_on_success_or_partial_failure() {
    let linked = link("serve");
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().net_listen(LOCAL.parse().unwrap());
    for fail in [false, true] {
        let mut wire =
            Wire::new("POST /submit HTTP/1.1\r\nHost: local\r\nContent-Length: 3\r\n\r\nabc");
        wire.writes_until_error = fail.then_some(5);
        let transcript = wire.transcript.clone();
        let mut transport = Transport {
            server: VecDeque::from([Listener {
                address: LOCAL.parse().unwrap(),
                wire: Some(wire),
                dropped: Default::default(),
            }]),
            ..Default::default()
        };
        let output = run(&plan, r#"["127.0.0.1:18080", 3]"#, &mut transport, &grants);
        assert!(output.contains(r#"target: "/submit""#), "{output}");
        let transcript = transcript.borrow();
        assert!(transcript.dropped);
        if fail {
            assert!(output.contains("first: Err(BrokenPipe)"), "{output}");
            assert_eq!(transcript.sent, b"HTTP/1.1 200 OK");
        } else {
            assert!(output.contains("first: Ok(())"), "{output}");
            assert!(transcript.sent.starts_with(b"HTTP/1.1 200 OK\r\n"));
            assert!(transcript.sent.ends_with(b"\r\n\r\nabc"));
        }
    }
}

#[test]
fn closing_or_responding_cannot_leave_a_usable_alias() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    for (source, marker, reuse) in [
        (
            include_str!("fixtures/network/tcp.tes"),
            "  _ ← close(socket)?\n",
            "  _ ← read(socket, count)\n",
        ),
        (
            include_str!("fixtures/network/serve.tes"),
            "  first ← respond(request.reply, 200, request.body)\n",
            "  _ ← respond(request.reply, 500, request.body)\n",
        ),
    ] {
        fs::write(&path, source.replace(marker, &format!("{marker}{reuse}"))).unwrap();
        let linked = Project::load(&path).unwrap().link().unwrap();
        let error = linked
            .ordered_plan()
            .err()
            .expect("accepted a stale handle");
        assert!(error.contains("already moved"), "{error}");
    }
}

#[test]
fn server_rejects_a_mismatched_local_endpoint_or_an_oversized_body() {
    let linked = link("serve");
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().net_listen(LOCAL.parse().unwrap());
    for (local, expected) in [(OTHER, "Denied"), (LOCAL, "LimitExceeded")] {
        let head = "POST /submit HTTP/1.1\r\nHost: local\r\nContent-Length: 9999999999\r\n\r\n";
        let mut wire = Wire::new(head);
        wire.local = local.parse().unwrap();
        let transcript = wire.transcript.clone();
        let mut transport = Transport {
            server: VecDeque::from([Listener {
                address: LOCAL.parse().unwrap(),
                wire: Some(wire),
                dropped: Default::default(),
            }]),
            ..Default::default()
        };
        let output = run(&plan, r#"["127.0.0.1:18080", 3]"#, &mut transport, &grants);
        assert!(output.contains(&format!("Err({expected})")), "{output}");
        let transcript = transcript.borrow();
        assert_eq!(transcript.read, if local == LOCAL { head.len() } else { 0 });
        assert!(transcript.sent.is_empty());
        assert!(transcript.dropped);
    }
}

#[test]
fn raw_tcp_separates_resolve_connect_and_listen_permissions() {
    let linked = link("tcp");
    let plan = linked.ordered_plan().unwrap().unwrap();
    let args = r#"["fixture.test", 18080, "127.0.0.1:18080", 3]"#;
    let mut transport = Transport::default();
    transport
        .resolutions
        .insert("fixture.test".into(), vec![LOCAL.parse().unwrap()]);
    let resolve = EffectGrants::default().net_resolve(resolve_grant("fixture.test"));
    let resolve_and_listen = resolve.clone().net_listen(LOCAL.parse().unwrap());
    assert!(run(&plan, args, &mut transport, &resolve_and_listen).contains("Err(Denied)"));
    assert_eq!(transport.resolved.len(), 1);
    assert!(transport.connected.is_empty());
    assert!(transport.listened.is_empty());

    let wire = Wire::new(b"abcdef".to_vec());
    let transcript = wire.transcript.clone();
    transport.client.push_back(wire);
    let grants = resolve.net_connect(ConnectTarget::tcp(LOCAL.parse().unwrap()));
    let result = run(&plan, args, &mut transport, &grants);
    assert!(
        result.contains(r#"answers: ["127.0.0.1:18080"]"#),
        "{result}"
    );
    assert!(result.contains("body: [97, 98, 99]"), "{result}");
    let transcript = transcript.borrow();
    assert_eq!(transcript.read, 3);
    assert_eq!(transcript.sent, b"abc");
    assert!(transcript.dropped);
}

#[test]
fn parallel_callbacks_cannot_capture_or_receive_network_handles() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    for (setup, body, output) in [
        ("", "parMap(x ↦ (x, handle), [1, 2])", "NetHandle"),
        (
            "  wrapper ← Some(handle)\n",
            "parMap(x ↦ (x, wrapper), [1, 2])",
            "Option NetHandle",
        ),
        (
            "  wrapper ← Box(handle)\n",
            "parMap(x ↦ (x, wrapper), [1, 2])",
            "Box",
        ),
        (
            "",
            "parMap(handleItem ↦ (1, handleItem), [handle, handle])",
            "NetHandle",
        ),
    ] {
        fs::write(
            &file,
            format!(
                "use std.net (connect)\ntype Box ← Box(NetHandle)\n\
             main(endpoint) : String → Result (Seq (Int, {output})) IOError ←\n  \
             handle ← connect(endpoint)?\n{setup}  Ok({body})\n"
            ),
        )
        .unwrap();
        let linked = Project::load(&file).unwrap().link().unwrap();
        let error = linked.ordered_plan().err().unwrap();
        assert!(
            error.contains("parMap") && error.contains("NetHandle"),
            "{error}"
        );
    }
}

#[test]
fn handles_cannot_escape_task_scope_or_be_captured_by_a_child() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    for (source, expected) in [
        (
            r#"use std.net (listen)
use std.task as task
acquire(endpoint, unit) ← listen(endpoint)
main(endpoint) : String → Result NetHandle IOError ← task.scope(acquire(endpoint))
"#,
            "cannot leave its owning task scope",
        ),
        (
            r#"use std.net (listen)
use std.task as task
run(endpoint, unit) : String × Unit → Result Unit IOError ←
  listener ← listen(endpoint)?
  wrapped ← Some(listener)
  _ ← task.spawn(unit ↦ (unit, wrapped), ["net.listen"])
  Ok(())
main(endpoint) : String → Result Unit IOError ← task.scope(run(endpoint))
"#,
            "spawn cannot capture a NetHandle",
        ),
    ] {
        fs::write(&file, source).unwrap();
        let linked = Project::load(&file).unwrap().link().unwrap();
        let error = linked.ordered_plan().err().unwrap();
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn each_application_drops_its_listener_and_stream_before_reusing_bindings() {
    let linked = link("scope");
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().net_listen(LOCAL.parse().unwrap());
    let mut transport = Transport::default();
    let probes: Vec<_> = (0..5)
        .map(|_| {
            let wire =
                Wire::new("POST /submit HTTP/1.1\r\nHost: local\r\nContent-Length: 1\r\n\r\nx");
            let stream = wire.transcript.clone();
            let listener = Rc::new(Cell::new(false));
            transport.server.push_back(Listener {
                address: LOCAL.parse().unwrap(),
                wire: Some(wire),
                dropped: listener.clone(),
            });
            (listener, stream)
        })
        .collect();
    let mut provider = VirtualProvider::default();
    let mut bindings =
        EffectBindings::new(&mut provider, &grants, &grants, &grants).with_network(&mut transport);
    let policy = CapturePolicy::new(Metadata, Metadata, Metadata, Metadata);
    let mut covered =
        OrderedScalarCoverage::new(&plan, Mode::Reference, policy, Classification::Public).unwrap();
    let check_released = |index: usize| {
        let (listener, stream) = &probes[index];
        assert!(listener.get(), "listener from run {index} is still open");
        let stream = stream.borrow();
        assert!(stream.dropped, "stream from run {index} is still open");
        assert!(
            stream.sent.is_empty(),
            "abandoning a reply wrote to the stream"
        );
    };
    let success = r#"["127.0.0.1:18080", 1, 41]"#;
    assert!(
        plan.run(success, false, &mut bindings)
            .unwrap()
            .0
            .contains("Ok(42)")
    );
    check_released(0);

    let overflow = format!(r#"["127.0.0.1:18080", 1, {}]"#, i64::MAX);
    let failure = covered.run(&overflow, false, &mut bindings).unwrap_err();
    assert_eq!(failure.class, FailureClass::Arithmetic);
    assert_eq!(covered.report().result_validation.attempts.value, 0);
    check_released(1);

    let failure = plan
        .run_entry(r#"["127.0.0.1:18080", 0, 41]"#, false, &mut bindings)
        .unwrap_err();
    assert_eq!(failure.class, FailureClass::HostOperation);
    assert!(failure.message.contains("LimitExceeded"));
    check_released(2);

    assert!(
        covered
            .run(success, false, &mut bindings)
            .unwrap()
            .0
            .contains("Ok(42)")
    );
    assert_eq!(covered.report().result_validation.successes.value, 1);
    check_released(3);

    let denied_body = r#"["127.0.0.1:18080", 0, 41]"#;
    let modeled = covered.run(denied_body, false, &mut bindings).unwrap().0;
    assert!(modeled.contains("Err(LimitExceeded)"));
    let report = covered.report();
    let variants = report
        .expression_sites
        .iter()
        .find_map(|site| site.returned_variants.as_ref())
        .unwrap();
    assert_eq!((variants.ok.value, variants.err.value), (1, 1));
    check_released(4);
}

#[test]
fn package_manifest_can_narrow_a_host_grant() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    fs::write(
        dir.path().join("src/main.tes"),
        include_str!("fixtures/network/get.tes"),
    )
    .unwrap();
    let manifest = dir.path().join("tessera.toml");
    let grants = r#"
[package]
name = "network_fixture"
version = "0.1.0"
[grants]
net_resolve = [{ host = "fixture.test", port = 18080 }]
net_listen = ["127.0.0.1:18080"]
"#;
    fs::write(&manifest, grants).unwrap();
    let linked = Project::load(dir.path()).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let mut transport = Transport::default();
    let args = r#"["http://127.0.0.1:18080/", 0]"#;
    assert!(run(&plan, args, &mut transport, &http_grant()).contains("Err(Denied)"));
    assert!(transport.connected.is_empty());

    fs::write(&manifest, format!(
        "{grants}net_connect = [{{ scheme = \"http\", host = \"127.0.0.1\", endpoint = \"{LOCAL}\" }}]\n"
    )).unwrap();
    let linked = Project::load(dir.path()).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    transport
        .client
        .push_back(Wire::new("HTTP/1.1 204 No Content\r\n\r\n"));
    assert!(run(&plan, args, &mut transport, &http_grant()).contains("status: 204"));
    assert_eq!(transport.connected.len(), 1);
}

#[test]
fn loopback_transport_uses_the_granted_static_name_and_port() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    assert!(std::time::Instant::now() < deadline);
                    thread::sleep(Duration::from_millis(1));
                }
                Err(error) => panic!("{error}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            assert!(request.len() < 1024);
            let mut byte = [0; 1];
            stream.read_exact(&mut byte).unwrap();
            request.push(byte[0]);
        }
        assert!(request.starts_with(b"GET /check HTTP/1.1\r\n"));
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
            .unwrap();
    });
    let host = "fixture.test";
    let mut transport = LoopbackTransport::default().with_host(host, endpoint.ip());
    let grants = EffectGrants::default()
        .net_resolve(ResolveTarget {
            host: host.into(),
            port: endpoint.port(),
        })
        .net_connect(ConnectTarget {
            scheme: NetworkScheme::Http,
            host: host.into(),
            endpoint,
        });
    let linked = link("get");
    let plan = linked.ordered_plan().unwrap().unwrap();
    let args = format!(r#"["http://{host}:{}/check", 2]"#, endpoint.port());
    let output = run(&plan, &args, &mut transport, &grants);
    server.join().unwrap();
    assert!(
        output.contains("status: 200") && output.contains("body: [111, 107]"),
        "{output}"
    );
}

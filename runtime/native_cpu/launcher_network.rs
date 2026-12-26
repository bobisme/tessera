//! TCP sockets and HTTP serving for a packaged program. The transport, the
//! table of sockets, the checks and the flags are the sources that the
//! interpreter compiles and stock Rust embeds; this file only connects them.
//!
//! Only the network launcher has this file. A program without sockets gets the
//! provider launcher, whose `launcher_no_network.rs` has nothing: in one shared
//! launcher, the constants and the unwinding tables of this code would stay in
//! every program. Only the helpers of HTTP refer to `http.rs`, and only those of
//! `resolve` and `get` to `network_client.rs` and `url`, so a linker leaves out
//! what a program does not use.
use super::{
    Failure, effects,
    modules::IoError,
    poll,
    provider::{Caller, Refused, Success, TaskPath, read_bytes, read_text, row_schema},
    provider_wire::Op,
    rows_v1::{self, Block, Cell},
    stop,
    wire::Cursor,
};
use effects::wire::{
    CONTROL, HTTP_GET, HTTP_RECEIVE, HTTP_RESPOND, NET_READ, NET_RESOLVE, NET_WRITE, TEXT,
};
pub(super) use network::SocketWait as Waiting;
use network::{
    Halt, Handle, LoopbackTransport, SocketDeadline, SocketOwner, SocketScope, remaining,
};
use network_grants::NetworkGrants;
use network_state::{NetworkGrant, NetworkState};
use std::{collections::BTreeMap, mem::ManuallyDrop, time::Duration};

macro_rules! network_provider_contract {
    () => {};
}
#[path = "../../src/modules/http.rs"]
mod http;
#[path = "../../src/modules/network.rs"]
mod network;
#[path = "../../src/modules/network_client.rs"]
mod network_client;
#[path = "../../src/modules/network_grants.rs"]
mod network_grants;
#[path = "../../src/modules/network_state.rs"]
#[allow(dead_code)]
mod network_state;

/// If some task can always run, the sockets of waiting tasks are looked at after
/// this many turns. The interpreter does the same.
const TURNS_PER_LOOK: u32 = 64;

#[derive(Clone, Copy)]
enum Capability {
    NetResolve,
    NetConnect,
    NetListen,
}

impl Capability {
    fn name(self) -> &'static str {
        match self {
            Self::NetResolve => "net.resolve",
            Self::NetConnect => "net.connect",
            Self::NetListen => "net.listen",
        }
    }
}

/// Nanoseconds of the monotonic clock.
#[derive(Clone)]
struct Instant(i64);

impl Instant {
    fn reached(&self, other: &Self) -> Result<bool, crate::ExecutionFailure> {
        Ok(self.0 >= other.0)
    }

    /// The time since an earlier instant.
    fn since(&self, other: &Self) -> Result<Duration, crate::ExecutionFailure> {
        Ok(Duration::from_nanos(self.0.abs_diff(other.0)))
    }
}

pub(super) struct Sockets {
    grants: NetworkGrants,
    /// The limits of each package.
    packages: Vec<NetworkGrants>,
    transport: Option<LoopbackTransport>,
    sockets: SocketScope,
    /// The sockets that tasks wait for, by the timer that ends the wait at the
    /// latest. If that is no longer pending, the wait has ended.
    waits: BTreeMap<u64, Waiting>,
    /// How often tasks took turns since the last look.
    turns: u32,
}

fn packages(limits: &[u8]) -> Option<Vec<NetworkGrants>> {
    let mut cursor = Cursor(limits);
    let mut packages = Vec::new();
    for _ in 0..cursor.number()? {
        let mut package = NetworkGrants::default();
        for _ in 0..cursor.number()? {
            package.parse(cursor.text()?.as_bytes()).ok()?;
        }
        packages.push(package);
    }
    cursor.0.is_empty().then_some(packages)
}

/// The word of a socket is one more than its slot, so the padding of an
/// aggregate names none. The other half of a handle tells the runs of one
/// process apart, and this process has one.
fn word((_, slot): Handle) -> u64 {
    slot + 1
}

fn handle(word: u64) -> Handle {
    (0, word.wrapping_sub(1))
}

/// An operation whose address its helper adds to the arguments.
type Added = unsafe fn(&mut NetworkState<'_>, *const u64) -> Result<Success, Halt>;

impl Sockets {
    pub(super) const EXIST: bool = true;

    /// Whether this argument is for [`Self::open`].
    pub(super) fn takes(arg: &[u8]) -> bool {
        arg == b"--network" || arg.starts_with(b"--net-")
    }

    /// Read the flags of a launch and the limits in the metadata, which have
    /// the form of flags too. Without limits, the program uses no sockets.
    pub(super) fn open(
        flags: &[&[u8]],
        limits: Option<&'static [u8]>,
    ) -> Result<Option<Self>, Failure<'static>> {
        let Some(limits) = limits else {
            return Ok(None);
        };
        let mut grants = NetworkGrants::default();
        for flag in flags {
            grants.parse(flag).map_err(Failure::diagnostic)?;
        }
        Ok(Some(Self {
            transport: grants.provider(),
            grants,
            packages: packages(limits).ok_or_else(super::invalid)?,
            sockets: SocketScope::default(),
            waits: BTreeMap::new(),
            turns: 0,
        }))
    }

    /// Whether the launch binds a transport.
    pub(super) fn bound(&self) -> bool {
        self.transport.is_some()
    }

    /// Attempt an operation for a task.
    ///
    /// It has a buffer of 8 KiB. In the frame of its caller, every operation of
    /// a task would take that much before the check for too little stack
    /// (`RESERVE` in `task_stacks_v1.rs`), and end without its report.
    ///
    /// # Safety
    /// `args` are the words that the helper of this transport passes.
    #[inline(never)]
    pub(super) unsafe fn call(
        &mut self,
        op: Op,
        transport: u64,
        args: *const u64,
        caller: Caller<'_>,
    ) -> Result<Success, Refused> {
        let deadline = match caller.deadline {
            Some(deadline) => {
                let now = caller.clock.now().map_err(Refused::Clock)?;
                let deadline = SocketDeadline::new(Instant(deadline), &Instant(now))
                    .map_err(|_| Refused::Invalid)?;
                // A task whose socket is always ready never waits, so nothing
                // else would end it.
                if !caller.again {
                    remaining(deadline.host).map_err(IoError::from)?;
                }
                Some(deadline.host)
            }
            None => None,
        };
        // One operation can need several rights: `get` looks up a name as well,
        // also after a redirect.
        let allowed = |capability: Capability, grant: NetworkGrant<'_>| {
            (caller.allows)(capability.name())
                && self.grants.allows(&grant)
                && self.packages.iter().all(|package| package.allows(&grant))
        };
        let owner = SocketOwner {
            path: caller.path.clone(),
            scope: caller.scope,
        };
        let binding = self.transport.as_mut().ok_or(Refused::Invalid)?;
        let sockets = &mut self.sockets;
        let mut state =
            NetworkState::new(binding, sockets, &allowed, owner, deadline, caller.again);
        // SAFETY: the caller's.
        unsafe { attempt(&mut state, op, transport, args) }.map_err(|ended| match ended {
            Ended::Halt(Halt::Error(error)) => error.into(),
            Ended::Halt(Halt::Wait(wait)) => Refused::Wait(wait),
            Ended::Invalid => Refused::Invalid,
        })
    }

    /// Block the program, which has no other task to run. The next attempt says
    /// whether the operation gives up.
    pub(super) fn block(wait: Waiting) {
        // Only the deadline of a task or a signal is an error here.
        let _ = network::block(wait, None);
    }

    /// Whether the operation sends. The first request to stop does not end it.
    pub(super) fn sends(wait: &Waiting) -> bool {
        wait.sends
    }

    /// How long an operation goes on waiting, in nanoseconds.
    pub(super) fn left(wait: &Waiting) -> i64 {
        let left = wait
            .deadline
            .saturating_duration_since(std::time::Instant::now());
        left.as_nanos().try_into().unwrap_or(i64::MAX)
    }

    /// Look at this socket until the timer is no longer pending.
    pub(super) fn watch(&mut self, timer: u64, wait: Waiting) {
        self.waits.insert(timer, wait);
    }

    /// Whether tasks have taken so many turns that it is time to look.
    pub(super) fn count_turn(&mut self) -> bool {
        self.turns += u32::from(!self.waits.is_empty());
        self.turns >= TURNS_PER_LOOK
    }

    /// Whether a task waits for a socket.
    pub(super) fn watches(&mut self, pending: impl Fn(u64) -> bool) -> bool {
        self.turns = 0;
        self.waits.retain(|&timer, _| pending(timer));
        !self.waits.is_empty()
    }

    /// Wait until a socket is ready, but not longer than `limit`. Return the
    /// timers of those that are.
    pub(super) fn look(&mut self, limit: Duration) -> Vec<u64> {
        let mut ready = network::wait_for(self.waits.values(), limit).into_iter();
        let ready = self
            .waits
            .extract_if(.., |_, _| ready.next().expect("one answer per socket"));
        ready.map(|(timer, _)| timer).collect()
    }

    /// The task will not attempt the operation again that it was waiting in.
    pub(super) fn abandon(&mut self, path: &TaskPath) {
        self.sockets.abandon(path);
    }

    pub(super) fn close_task(&mut self, path: &TaskPath) {
        self.sockets.close_owner(path);
    }

    pub(super) fn close_scope(&mut self, scope: u64) {
        self.sockets.close_scope(scope);
    }
}

/// Why an attempt has no result.
enum Ended {
    Halt(Halt),
    Invalid,
}

impl<T: Into<Halt>> From<T> for Ended {
    fn from(halt: T) -> Self {
        Self::Halt(halt.into())
    }
}

/// # Safety
/// As for [`Sockets::call`].
unsafe fn attempt(
    state: &mut NetworkState<'_>,
    op: Op,
    transport: u64,
    args: *const u64,
) -> Result<Success, Ended> {
    // SAFETY: the transport says which words the helper passed, and what they
    // borrow is live until the call returns.
    let word_at = |at| unsafe { args.add(at).read() };
    let text = || unsafe { read_text(args) }.ok_or(Ended::Invalid);
    Ok(match (op, transport) {
        (Op::NetConnect, TEXT) => Success::Word(word(state.connect(text()?)?)),
        (Op::NetListen, TEXT) => Success::Word(word(state.listen(text()?)?)),
        // The first word is the phase.
        (Op::NetAccept, CONTROL) => Success::Word(word(state.accept(handle(word_at(1)))?)),
        (Op::NetClose, CONTROL) => {
            state.close(handle(word_at(1)))?;
            Success::Word(0)
        }
        (Op::NetRead, NET_READ) => {
            let bytes = state.read(handle(word_at(0)), word_at(1) as i64)?;
            Success::Value(super::bytes_v1::take(bytes).ok_or(Ended::Invalid)?)
        }
        (Op::NetWrite, NET_WRITE) => {
            let bytes = unsafe { read_bytes(args.add(1)) }.ok_or(Ended::Invalid)?;
            state.write(handle(word_at(0)), bytes)?;
            Success::Word(0)
        }
        (Op::HttpReceive, HTTP_RECEIVE)
        | (Op::HttpRespond, HTTP_RESPOND)
        | (Op::NetResolve, NET_RESOLVE)
        | (Op::HttpGet, HTTP_GET) => {
            // SAFETY: only the helpers below use these transports, and each
            // passes the address of its own function first.
            unsafe {
                let run = std::mem::transmute::<*const (), Added>(word_at(0) as *const ());
                run(state, args.add(1))?
            }
        }
        _ => return Err(Ended::Invalid),
    })
}

/// A connection, a limit and the layout of the result in; one row with the
/// method, the target, the body and the pending reply out.
unsafe fn receive(state: &mut NetworkState<'_>, args: *const u64) -> Result<Success, Halt> {
    let [connection, limit] = unsafe { args.cast::<[u64; 2]>().read() };
    let schema = unsafe { row_schema(args.add(2)) };
    let (request, reply) = state.receive(handle(connection), limit as i64)?;
    let row = [
        Cell::Text(&request.method),
        Cell::Text(&request.target),
        Cell::Bytes(&request.body),
        Cell::Word(word(reply) as i64),
    ];
    Ok(owner(Block::collect(schema, 1, std::iter::once(row))))
}

fn owner(rows: Option<Block>) -> Success {
    // The interpreter's copy also ends the process without memory.
    let rows =
        rows.unwrap_or_else(|| std::alloc::handle_alloc_error(std::alloc::Layout::new::<u64>()));
    Success::Value(ManuallyDrop::new(rows).handle())
}

/// A URL, a limit and the layout of the result in; one row with the status and
/// the body out.
unsafe fn get(state: &mut NetworkState<'_>, args: *const u64) -> Result<Success, Halt> {
    let url = unsafe { read_text(args) }.ok_or(IoError::Unavailable)?;
    let limit = unsafe { args.add(2).read() } as i64;
    let schema = unsafe { row_schema(args.add(3)) };
    let response = state.get(url, limit)?;
    let row = [
        Cell::Word(response.status.into()),
        Cell::Bytes(&response.body),
    ];
    Ok(owner(Block::collect(schema, 1, std::iter::once(row))))
}

/// A host name and a port in; a sequence of addresses out.
unsafe fn resolve(state: &mut NetworkState<'_>, args: *const u64) -> Result<Success, Halt> {
    let host = unsafe { read_text(args) }.ok_or(IoError::Unavailable)?;
    let port = unsafe { args.add(2).read() } as i64;
    let found = state.resolve(host, port)?;
    let found: Vec<_> = found.iter().map(ToString::to_string).collect();
    let rows = found.iter().map(|at| [Cell::Text(at), Cell::Word(0)]);
    Ok(owner(Block::collect(rows_v1::STRING, found.len(), rows)))
}

/// A pending reply, a status and a body in.
unsafe fn respond(state: &mut NetworkState<'_>, args: *const u64) -> Result<Success, Halt> {
    let [reply, status] = unsafe { args.cast::<[u64; 2]>().read() };
    let body = unsafe { read_bytes(args.add(2)) }.ok_or(IoError::Unavailable)?;
    state.respond(handle(reply), status as i64, body)?;
    Ok(Success::Word(0))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_http_receive_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    // The connection, the limit and the layout of the row.
    unsafe { effects::with_address::<5, 8>(HTTP_RECEIVE, a, r, receive as Added as usize as u64) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_http_respond_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    // The reply, the status and the body.
    unsafe { effects::with_address::<4, 7>(HTTP_RESPOND, a, r, respond as Added as usize as u64) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_http_get_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    // The URL, the limit and the layout of the row.
    unsafe { effects::with_address::<6, 9>(HTTP_GET, a, r, get as Added as usize as u64) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_net_resolve_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    // The name and the port.
    unsafe { effects::with_address::<3, 6>(NET_RESOLVE, a, r, resolve as Added as usize as u64) }
}

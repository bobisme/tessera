//! TCP sockets and HTTP serving for a packaged program. The transport, the
//! table of sockets, the checks and the flags are the sources that the
//! interpreter compiles and stock Rust embeds; this file only connects them.
//!
//! Only the network launcher has this file. A program without sockets gets the
//! provider launcher, whose `launcher_no_network.rs` has nothing: in one shared
//! launcher, the constants and the unwinding tables of this code would stay in
//! every program. Only the two HTTP helpers refer to `http.rs`, so a linker
//! leaves that out of a program that uses no more than TCP.
use super::{
    Failure, effects,
    modules::IoError,
    provider::{Refused, Success, TaskPath, read_bytes, read_text, row_schema},
    provider_wire::Op,
    rows_v1::{Block, Cell},
    wire::Cursor,
};
use effects::wire::{CONTROL, HTTP_RECEIVE, HTTP_RESPOND, NET_READ, NET_WRITE, TEXT};
use network::{Halt, Handle, LoopbackTransport, SocketOwner, SocketScope};
use network_grants::NetworkGrants;
use network_state::{NetworkGrant, NetworkState};
use std::{mem::ManuallyDrop, time::Duration};

macro_rules! network_provider_contract {
    () => {};
}
#[path = "../../src/modules/http.rs"]
mod http;
#[path = "../../src/modules/network.rs"]
#[allow(dead_code)] // Used by name lookups (bn-19f2) and tasks (bn-3sz2x).
mod network;
#[path = "../../src/modules/network_grants.rs"]
mod network_grants;
#[path = "../../src/modules/network_state.rs"]
#[allow(dead_code)]
mod network_state;
#[path = "../../src/modules/poll.rs"]
mod poll;

/// `http.get` is not packaged yet (bn-19f2), so nothing is ever fetched.
mod network_client {
    pub(super) enum Fetched {}
}

/// A signal ends a packaged program at once (bn-2fj2g), so none ends a wait.
mod stop {
    use std::io;

    pub(super) fn interrupted() -> bool {
        false
    }

    pub(super) fn interrupted_error() -> io::Error {
        io::ErrorKind::ConnectionAborted.into()
    }

    pub(super) fn wake_descriptor() -> i32 {
        -1
    }
}

enum Capability {
    NetConnect,
    NetListen,
}

/// What the deadline of a task is made of. No packaged task uses a socket yet,
/// so nothing makes one (bn-3sz2x).
#[derive(Clone)]
struct Instant(i64);

#[allow(dead_code)]
impl Instant {
    fn reached(&self, other: &Self) -> Result<bool, crate::ExecutionFailure> {
        Ok(self.0 >= other.0)
    }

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

/// An operation of `http.rs`, whose address its helper adds to the arguments.
type Http = unsafe fn(&mut NetworkState<'_>, *const u64) -> Result<Success, Halt>;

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
        }))
    }

    /// Whether the launch binds a transport.
    pub(super) fn bound(&self) -> bool {
        self.transport.is_some()
    }

    /// Attempt an operation until it has a result. A wait blocks the program:
    /// one that opens a task scope or a group is refused, so there is nothing
    /// else to run (bn-3sz2x).
    ///
    /// # Safety
    /// `args` are the words that the helper of this transport passes.
    pub(super) unsafe fn call(
        &mut self,
        op: Op,
        transport: u64,
        args: *const u64,
    ) -> Result<Success, Refused> {
        let allowed = |_: Capability, grant: NetworkGrant<'_>| {
            self.grants.allows(&grant) && self.packages.iter().all(|package| package.allows(&grant))
        };
        let binding = self.transport.as_mut().ok_or(Refused::Invalid)?;
        let mut again = false;
        loop {
            let owner = SocketOwner {
                path: TaskPath::default(),
                scope: None,
            };
            let sockets = &mut self.sockets;
            let mut state = NetworkState::new(binding, sockets, &allowed, owner, None, again);
            // SAFETY: the caller's.
            match unsafe { attempt(&mut state, op, transport, args) } {
                Ok(value) => return Ok(value),
                Err(Ended::Invalid) => return Err(Refused::Invalid),
                Err(Ended::Halt(Halt::Error(error))) => return Err(error.into()),
                Err(Ended::Halt(Halt::Wait(wait))) => network::block(wait, None)?,
            }
            again = true;
        }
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
        (Op::HttpReceive, HTTP_RECEIVE) | (Op::HttpRespond, HTTP_RESPOND) => {
            // SAFETY: only the two helpers below use these transports, and
            // each passes the address of its own function first.
            unsafe {
                let run = std::mem::transmute::<*const (), Http>(word_at(0) as *const ());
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
    // The interpreter's copy also ends the process without memory.
    let row = Block::collect(schema, 1, std::iter::once(row)).unwrap_or_else(|| {
        std::alloc::handle_alloc_error(std::alloc::Layout::for_value(&*request.body))
    });
    Ok(Success::Value(ManuallyDrop::new(row).handle()))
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
    unsafe { effects::with_address::<5, 8>(HTTP_RECEIVE, a, r, receive as Http as usize as u64) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_http_respond_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    // The reply, the status and the body.
    unsafe { effects::with_address::<4, 7>(HTTP_RESPOND, a, r, respond as Http as usize as u64) }
}

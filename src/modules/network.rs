//! Address-scoped, explicitly bound TCP transports.
use super::{IoError, stop};
use crate::task::Path;
use serde::{Deserialize, Serialize};
#[cfg(not(target_os = "linux"))]
use std::any::Any as Descriptor;
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd as Descriptor;
use std::{
    cell::Cell,
    collections::BTreeMap,
    future::poll_fn,
    io::{self, Read, Write},
    net::{IpAddr, SocketAddr, TcpListener, TcpStream},
    pin::Pin,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};

pub const MAX_BODY_BYTES: usize = 1024 * 1024;
const MAX_SOCKETS: usize = 64;
pub(crate) const MAX_ADDRESSES: usize = 16;
pub(crate) const TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum NetworkScheme {
    Tcp,
    Http,
    Https,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct ResolveTarget {
    pub host: String,
    pub port: u16,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct ConnectTarget {
    pub scheme: NetworkScheme,
    pub host: String,
    pub endpoint: SocketAddr,
}

impl ConnectTarget {
    pub fn tcp(endpoint: SocketAddr) -> Self {
        Self {
            scheme: NetworkScheme::Tcp,
            host: endpoint.ip().to_string(),
            endpoint,
        }
    }
}

/// Trusted embedding boundary. A connection is to the supplied numeric
/// endpoint only, never a second DNS lookup or proxy. For HTTPS the
/// transport must authenticate the TLS peer as `target.host` before
/// returning, or reject the operation. All operations honor their timeout.
///
/// Streams and listeners come in two kinds. One that returns a `descriptor` is
/// nonblocking: a call that cannot go on fails with `WouldBlock`, and other
/// tasks run until the descriptor is ready. Without a descriptor, a call blocks
/// the whole program, at most for its timeout.
pub trait NetworkTransport {
    network_provider_contract!();

    fn resolve(
        &mut self,
        target: &ResolveTarget,
        output: &mut [SocketAddr],
        timeout: Duration,
    ) -> io::Result<usize>;

    fn connect(
        &mut self,
        target: &ConnectTarget,
        timeout: Duration,
    ) -> io::Result<Box<dyn NetworkStream>>;

    fn listen(
        &mut self,
        endpoint: SocketAddr,
        timeout: Duration,
    ) -> io::Result<Box<dyn NetworkListener>>;
}

pub trait NetworkStream: Read + Write {
    fn peer_addr(&self) -> io::Result<SocketAddr>;
    fn local_addr(&self) -> io::Result<SocketAddr>;
    /// Limit the calls that follow. Streams with a descriptor ignore this.
    fn set_timeout(&mut self, timeout: Duration) -> io::Result<()>;
    /// The Linux descriptor of a nonblocking stream.
    fn descriptor(&self) -> Option<i32> {
        None
    }
}

pub trait NetworkListener {
    fn local_addr(&self) -> io::Result<SocketAddr>;
    /// A listener with a descriptor ignores `timeout`.
    fn accept(&mut self, timeout: Duration) -> io::Result<Box<dyn NetworkStream>>;
    /// The Linux descriptor of a nonblocking listener.
    fn descriptor(&self) -> Option<i32> {
        None
    }
}

/// Explicit native provider for loopback TCP and cleartext HTTP. DNS is
/// supplied as an exact static mapping, with no ambient resolver.
#[derive(Default)]
pub struct LoopbackTransport {
    hosts: BTreeMap<String, IpAddr>,
}

impl LoopbackTransport {
    pub fn with_host(mut self, host: impl Into<String>, address: IpAddr) -> Self {
        self.hosts.insert(host.into(), address);
        self
    }
}

impl NetworkTransport for LoopbackTransport {
    fn resolve(
        &mut self,
        target: &ResolveTarget,
        output: &mut [SocketAddr],
        _timeout: Duration,
    ) -> io::Result<usize> {
        let ip = target
            .host
            .parse()
            .ok()
            .or_else(|| self.hosts.get(&target.host).copied())
            .ok_or(io::ErrorKind::NotFound)?;
        require_loopback(ip)?;
        *output.first_mut().ok_or(io::ErrorKind::InvalidInput)? = (ip, target.port).into();
        Ok(1)
    }

    fn connect(
        &mut self,
        target: &ConnectTarget,
        timeout: Duration,
    ) -> io::Result<Box<dyn NetworkStream>> {
        require_loopback(target.endpoint.ip())?;
        if target.scheme == NetworkScheme::Https {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let stream = TcpStream::connect_timeout(&target.endpoint, timeout)?;
        Ok(Box::new(LoopbackStream::new(stream)?))
    }

    fn listen(
        &mut self,
        endpoint: SocketAddr,
        _timeout: Duration,
    ) -> io::Result<Box<dyn NetworkListener>> {
        require_loopback(endpoint.ip())?;
        let listener = TcpListener::bind(endpoint)?;
        listener.set_nonblocking(true)?;
        Ok(Box::new(NonblockingListener(listener)))
    }
}

/// Other platforms have no [`wait_for`], so their sockets block.
const NONBLOCKING: bool = cfg!(target_os = "linux");

fn descriptor(#[allow(unused)] socket: &impl Descriptor) -> Option<i32> {
    #[cfg(target_os = "linux")]
    return Some(socket.as_raw_fd());
    #[cfg(not(target_os = "linux"))]
    None
}

fn require_loopback(ip: IpAddr) -> io::Result<()> {
    if ip.is_loopback() {
        Ok(())
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

/// Without a descriptor, because an embedder's stream may be a blocking one.
impl NetworkStream for TcpStream {
    fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.peer_addr()
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.local_addr()
    }

    fn set_timeout(&mut self, timeout: Duration) -> io::Result<()> {
        self.set_read_timeout(Some(timeout))?;
        self.set_write_timeout(Some(timeout))
    }
}

/// Nonblocking where [`NONBLOCKING`] says so.
struct LoopbackStream(TcpStream);

impl LoopbackStream {
    fn new(stream: TcpStream) -> io::Result<Self> {
        stream.set_nonblocking(NONBLOCKING)?;
        Ok(Self(stream))
    }
}

impl Read for LoopbackStream {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        self.0.read(output)
    }
}

impl Write for LoopbackStream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl NetworkStream for LoopbackStream {
    fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.0.peer_addr()
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.local_addr()
    }

    fn set_timeout(&mut self, timeout: Duration) -> io::Result<()> {
        self.0.set_timeout(timeout)
    }

    fn descriptor(&self) -> Option<i32> {
        descriptor(&self.0)
    }
}

struct NonblockingListener(TcpListener);

impl NetworkListener for NonblockingListener {
    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.local_addr()
    }

    fn descriptor(&self) -> Option<i32> {
        descriptor(&self.0)
    }

    fn accept(&mut self, timeout: Duration) -> io::Result<Box<dyn NetworkStream>> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.0.accept() {
                Ok((stream, _)) => return Ok(Box::new(LoopbackStream::new(stream)?)),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock && !NONBLOCKING => {
                    if stop::interrupted() {
                        return Err(stop::interrupted_error());
                    }
                    std::thread::sleep(remaining(deadline)?.min(Duration::from_millis(2)));
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                    remaining(deadline)?;
                }
                Err(error) => return Err(error),
            }
        }
    }
}

pub(crate) fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|left| !left.is_zero())
        .ok_or_else(|| io::ErrorKind::TimedOut.into())
}

/// What an operation on a nonblocking socket waits for.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SocketWait {
    pub descriptor: i32,
    /// Whether it waits to send. The first request to stop the program does
    /// not end such a wait, because a message may be sent in part.
    pub sends: bool,
    /// When the operation gives up.
    pub deadline: Instant,
}

/// Why an attempt at an operation has no result.
#[derive(Debug)]
pub(crate) enum Halt {
    Error(IoError),
    /// Attempt it again when the socket is ready or the deadline has passed.
    Wait(SocketWait),
}

impl From<IoError> for Halt {
    fn from(error: IoError) -> Self {
        Self::Error(error)
    }
}

impl From<io::Error> for Halt {
    fn from(error: io::Error) -> Self {
        Self::Error(error.into())
    }
}

/// Wait until one of the sockets is ready, `limit` has passed or a signal ends
/// this wait; see `stop::interrupt_waits`. Return which sockets are ready.
#[cfg(target_os = "linux")]
pub(crate) fn wait_for<'a>(
    waits: impl IntoIterator<Item = &'a SocketWait>,
    limit: Duration,
) -> Vec<bool> {
    let watch = |fd, events| libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    let mut watched = vec![watch(stop::wake_descriptor(), libc::POLLIN)];
    watched.extend(waits.into_iter().map(|wait| {
        let events = if wait.sends {
            libc::POLLOUT
        } else {
            libc::POLLIN
        };
        watch(wait.descriptor, events)
    }));
    let start = Instant::now();
    loop {
        super::poll::poll(&mut watched, Some(limit.saturating_sub(start.elapsed())));
        // An interruption can also come from a signal that means nothing here.
        if watched.iter().any(|entry| entry.revents != 0) || start.elapsed() >= limit {
            let sockets = watched[1..].iter();
            return sockets.map(|entry| entry.revents != 0).collect();
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn wait_for<'a>(
    waits: impl IntoIterator<Item = &'a SocketWait>,
    _: Duration,
) -> Vec<bool> {
    unreachable!("{} blocking sockets", waits.into_iter().count())
}

/// Block the program until the socket of `wait` is ready, but not longer than
/// the operation or its task may take.
pub(crate) fn block(wait: SocketWait, task_deadline: Option<Instant>) -> Result<(), IoError> {
    let deadline = task_deadline.map_or(wait.deadline, |at| at.min(wait.deadline));
    // At its own deadline, the operation still gets a last attempt.
    let left = match remaining(deadline) {
        Err(_) if deadline == wait.deadline => return Ok(()),
        left => left?,
    };
    let ready = wait_for([&wait], left)[0];
    if !ready && !wait.sends && stop::interrupted() {
        return Err(stop::interrupted_error().into());
    }
    if !ready && deadline != wait.deadline {
        remaining(deadline)?;
    }
    Ok(())
}

/// The time that an operation has.
#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub deadline: Instant,
    /// The deadline around the task. It limits calls that block. A task that
    /// waits is cancelled at this deadline instead.
    pub task: Option<Instant>,
}

impl Limits {
    pub fn blocking(self) -> io::Result<Duration> {
        remaining(self.task.map_or(self.deadline, |at| at.min(self.deadline)))
    }

    /// Call a socket. Pass a timeout to one without a descriptor.
    pub fn call<T>(
        self,
        descriptor: Option<i32>,
        sends: bool,
        mut call: impl FnMut(Option<Duration>) -> io::Result<T>,
    ) -> Result<T, Halt> {
        loop {
            let Some(descriptor) = descriptor else {
                if !sends && stop::interrupted() {
                    return Err(stop::interrupted_error().into());
                }
                match call(Some(self.blocking()?)) {
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    result => return Ok(result?),
                }
            };
            // What is ready counts, even if other tasks kept this one from
            // looking until after its deadline.
            return match call(None) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    remaining(self.deadline)?;
                    Err(Halt::Wait(SocketWait {
                        descriptor,
                        sends,
                        deadline: self.deadline,
                    }))
                }
                result => Ok(result?),
            };
        }
    }

    pub fn read(
        self,
        stream: &mut (impl NetworkStream + ?Sized),
        output: &mut [u8],
    ) -> Result<usize, Halt> {
        self.call(stream.descriptor(), false, |timeout| {
            timeout.map_or(Ok(()), |timeout| stream.set_timeout(timeout))?;
            stream.read(output)
        })
    }

    /// Send the rest of a message, of which `sent` bytes have been sent.
    pub fn send(
        self,
        stream: &mut (impl NetworkStream + ?Sized),
        message: [&[u8]; 2],
        sent: &mut usize,
    ) -> Result<(), Halt> {
        let descriptor = stream.descriptor();
        let mut start = 0;
        for part in message {
            while let Some(rest) = part.get(*sent - start..).filter(|rest| !rest.is_empty()) {
                let count = self.call(descriptor, true, |timeout| {
                    timeout.map_or(Ok(()), |timeout| stream.set_timeout(timeout))?;
                    stream.write(rest)
                })?;
                if count == 0 {
                    return Err(io::Error::from(io::ErrorKind::WriteZero).into());
                }
                *sent += count;
            }
            start += part.len();
        }
        self.call(descriptor, true, |timeout| {
            timeout.map_or(Ok(()), |timeout| stream.set_timeout(timeout))?;
            stream.flush()
        })
    }
}

/// The stream of an [`Exchange`].
pub(crate) struct Link {
    pub stream: Box<dyn NetworkStream>,
    limits: Limits,
    waits: Rc<Cell<Option<SocketWait>>>,
}

impl Link {
    async fn attempt<T>(
        &mut self,
        mut call: impl FnMut(Limits, &mut dyn NetworkStream) -> Result<T, Halt>,
    ) -> Result<T, IoError> {
        poll_fn(|_| match call(self.limits, self.stream.as_mut()) {
            Err(Halt::Wait(wait)) => {
                self.waits.set(Some(wait));
                Poll::Pending
            }
            Err(Halt::Error(error)) => Poll::Ready(Err(error)),
            Ok(value) => Poll::Ready(Ok(value)),
        })
        .await
    }

    pub async fn read(&mut self, output: &mut [u8]) -> Result<usize, IoError> {
        self.attempt(|limits, stream| limits.read(stream, output))
            .await
    }

    pub async fn send(&mut self, message: &[u8]) -> Result<(), IoError> {
        let mut sent = 0;
        self.attempt(|limits, stream| limits.send(stream, [message, &[]], &mut sent))
            .await
    }
}

/// Several reads and writes that belong together, and can wait in each.
pub(crate) struct Exchange<T> {
    steps: Pin<Box<dyn Future<Output = Result<T, IoError>>>>,
    waits: Rc<Cell<Option<SocketWait>>>,
}

impl<T> Exchange<T> {
    pub fn new<F: Future<Output = Result<T, IoError>> + 'static>(
        stream: Box<dyn NetworkStream>,
        limits: Limits,
        steps: impl FnOnce(Link) -> F,
    ) -> Self {
        let waits = Rc::new(Cell::new(None));
        let link = Link {
            stream,
            limits,
            waits: waits.clone(),
        };
        Self {
            steps: Box::pin(steps(link)),
            waits,
        }
    }

    pub fn attempt(&mut self) -> Result<T, Halt> {
        let mut context = Context::from_waker(Waker::noop());
        match self.steps.as_mut().poll(&mut context) {
            Poll::Ready(result) => Ok(result?),
            Poll::Pending => Err(Halt::Wait(self.waits.take().expect("what it waits for"))),
        }
    }
}

impl From<io::Error> for IoError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::PermissionDenied => Self::Denied,
            io::ErrorKind::BrokenPipe => Self::BrokenPipe,
            io::ErrorKind::NotFound => Self::NotFound,
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Self::TimedOut,
            _ => Self::Unavailable,
        }
    }
}

#[derive(Default)]
pub(crate) struct SocketScope {
    id: Option<u64>,
    next: u64,
    sockets: BTreeMap<u64, Entry>,
    /// The operation that each waiting task will attempt again.
    waiting: BTreeMap<Path, Operation>,
}

/// An operation that has begun.
pub(crate) struct Operation {
    pub deadline: Instant,
    pub progress: Progress,
}

/// What an operation needs for its next attempt.
#[derive(Default)]
pub(crate) enum Progress {
    #[default]
    Nothing,
    /// How many bytes a write to this socket has sent.
    Write(Handle, usize),
    Respond(super::http::Sending),
    Receive(
        Authority,
        Exchange<(super::http::HttpRequest, super::http::PendingReply)>,
    ),
    /// How many redirects were followed, and the URL of this request.
    Get(usize, String, Exchange<super::network_client::Fetched>),
}

impl Progress {
    /// Whether it has taken its socket out of the table. The connection of a
    /// `get` was never in there. The number of tasks limits those.
    fn holds_socket(&self) -> bool {
        matches!(self, Self::Respond(..) | Self::Receive(..))
    }
}

struct Entry {
    owner: SocketOwner,
    authority: Authority,
    socket: Socket,
}

#[derive(Clone)]
pub(crate) struct SocketOwner {
    pub path: Path,
    pub scope: Option<u64>,
}

#[derive(Clone)]
pub(crate) struct SocketDeadline {
    pub logical: super::Instant,
    pub host: Instant,
}

impl SocketDeadline {
    /// `now` is the time on the clock of the program. The host clock is read
    /// here, so always after that one. If the thread is paused in between, the
    /// socket gives up later than `logical`, which only makes a result late. In
    /// the other order it would give up earlier, and an operation that waits
    /// until `logical` would take the timeout for a result in time (bn-2l1ts).
    pub fn new(
        logical: super::Instant,
        now: &super::Instant,
    ) -> Result<Self, crate::ExecutionFailure> {
        let remaining = if now.reached(&logical)? {
            0
        } else {
            logical
                .since(now)
                .map_or(u64::MAX, |left| left.as_nanos() as u64)
        };
        let host = Instant::now();
        let host = host
            .checked_add(Duration::from_nanos(remaining))
            .unwrap_or_else(|| host + TIMEOUT);
        Ok(Self { logical, host })
    }

    pub fn intersect(&mut self, outer: &Self) -> Result<(), crate::ExecutionFailure> {
        if self.logical.reached(&outer.logical)? {
            self.logical = outer.logical.clone();
        }
        self.host = self.host.min(outer.host);
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) enum Authority {
    Connect(ConnectTarget),
    Listen(SocketAddr),
}

pub(crate) enum Socket {
    Listener(Box<dyn NetworkListener>),
    Stream(Box<dyn NetworkStream>),
    Reply(Box<super::http::PendingReply>),
}

// The tuple is an unforgeable scalar handle: the language cannot construct
// handles from numbers, and the scope ID is never reused.
pub(crate) type Handle = (u64, u64);

impl SocketScope {
    pub fn check_capacity(&self) -> Result<(), IoError> {
        let held = (self.waiting.values())
            .filter(|operation| operation.progress.holds_socket())
            .count();
        if self.sockets.len() + held >= MAX_SOCKETS {
            return Err(IoError::LimitExceeded);
        }
        Ok(())
    }

    /// The operation that the task was waiting in, if this is another attempt.
    pub fn resume(&mut self, owner: &Path, again: bool) -> Option<Operation> {
        if !again {
            self.abandon(owner);
        }
        self.waiting.remove(owner)
    }

    pub fn wait(&mut self, owner: &Path, deadline: Instant, progress: Progress) {
        let operation = Operation { deadline, progress };
        self.waiting.insert(owner.clone(), operation);
    }

    /// The task will not attempt its operation again, because it was cancelled.
    /// A message that was sent in part closes its connection, so that nothing
    /// can follow the part.
    pub fn abandon(&mut self, owner: &Path) {
        if let Some(operation) = self.waiting.remove(owner)
            && let Progress::Write((_, slot), sent) = operation.progress
            && sent > 0
        {
            self.sockets.remove(&slot);
        }
    }

    pub fn insert(
        &mut self,
        owner: SocketOwner,
        authority: Authority,
        socket: Socket,
    ) -> Result<Handle, IoError> {
        static NEXT_SCOPE: AtomicU64 = AtomicU64::new(0);
        self.check_capacity()?;
        let id = match self.id {
            Some(id) => id,
            None => {
                let id = NEXT_SCOPE
                    .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
                    .map_err(|_| IoError::LimitExceeded)?;
                self.id = Some(id);
                id
            }
        };
        let slot = self.next;
        self.next = self.next.checked_add(1).ok_or(IoError::LimitExceeded)?;
        self.sockets.insert(
            slot,
            Entry {
                owner,
                authority,
                socket,
            },
        );
        Ok((id, slot))
    }

    pub fn authority(&self, (id, slot): Handle, owner: &Path) -> Result<&Authority, IoError> {
        if Some(id) != self.id {
            return Err(IoError::Denied);
        }
        let entry = self.sockets.get(&slot).ok_or(IoError::NotFound)?;
        if &entry.owner.path != owner {
            return Err(IoError::Denied);
        }
        Ok(&entry.authority)
    }

    pub fn get(&mut self, handle: Handle, owner: &Path) -> Result<&mut Socket, IoError> {
        self.authority(handle, owner)?;
        Ok(&mut self
            .sockets
            .get_mut(&handle.1)
            .expect("checked handle")
            .socket)
    }

    pub fn remove(&mut self, handle: Handle, owner: &Path) -> Result<(Authority, Socket), IoError> {
        self.authority(handle, owner)?;
        let entry = self.sockets.remove(&handle.1).expect("checked handle");
        Ok((entry.authority, entry.socket))
    }

    pub fn close_owner(&mut self, owner: &Path) {
        self.waiting.remove(owner);
        self.sockets.retain(|_, entry| &entry.owner.path != owner);
    }

    pub fn close_scope(&mut self, scope: u64) {
        self.sockets
            .retain(|_, entry| entry.owner.scope != Some(scope));
    }
}

pub(crate) fn byte_limit(count: i64) -> Result<usize, IoError> {
    let limit = usize::try_from(count).map_err(|_| IoError::LimitExceeded)?;
    if limit > MAX_BODY_BYTES {
        return Err(IoError::LimitExceeded);
    }
    Ok(limit)
}

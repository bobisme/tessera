//! Address-scoped, explicitly bound TCP transports.
use super::IoError;
use crate::task::Path;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
    net::{IpAddr, SocketAddr, TcpListener, TcpStream},
    sync::atomic::{AtomicU64, Ordering},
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
pub trait NetworkTransport {
    /// Advertise the transport method family, independently of endpoint grants.
    fn provider_contract(
        &self,
        signature: super::ProviderSignature,
    ) -> Option<super::ProviderContract> {
        use super::{Capability, ProviderContract, ProviderRecovery, ProviderSignature};
        matches!(
            signature,
            ProviderSignature::V1(
                Capability::NetResolve
                    | Capability::NetConnect
                    | Capability::NetListen
                    | Capability::NetStream
            )
        )
        .then_some(ProviderContract::new(
            signature,
            ProviderRecovery::NonRecoverable,
        ))
    }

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
    fn set_timeout(&mut self, timeout: Duration) -> io::Result<()>;
}

pub trait NetworkListener {
    fn local_addr(&self) -> io::Result<SocketAddr>;
    fn accept(&mut self, timeout: Duration) -> io::Result<Box<dyn NetworkStream>>;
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
        Ok(Box::new(TcpStream::connect_timeout(
            &target.endpoint,
            timeout,
        )?))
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

fn require_loopback(ip: IpAddr) -> io::Result<()> {
    if ip.is_loopback() {
        Ok(())
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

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

struct NonblockingListener(TcpListener);

impl NetworkListener for NonblockingListener {
    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.local_addr()
    }

    fn accept(&mut self, timeout: Duration) -> io::Result<Box<dyn NetworkStream>> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.0.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false)?;
                    return Ok(Box::new(stream));
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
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

/// Apply the same deadline to every underlying read, write and flush.
pub(crate) struct Timed<'a>(pub &'a mut dyn NetworkStream, pub Instant);

impl Read for Timed<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        self.0.set_timeout(remaining(self.1)?)?;
        self.0.read(output)
    }
}

impl Write for Timed<'_> {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        self.0.set_timeout(remaining(self.1)?)?;
        self.0.write(input)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.set_timeout(remaining(self.1)?)?;
        self.0.flush()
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
    pub fn new(
        logical: super::Instant,
        now: &super::Instant,
        host: Instant,
    ) -> Result<Self, crate::ExecutionFailure> {
        let remaining = if now.reached(&logical)? {
            0
        } else {
            logical
                .since(now)
                .map_or(u64::MAX, |left| left.as_nanos() as u64)
        };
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
        if self.sockets.len() == MAX_SOCKETS {
            return Err(IoError::LimitExceeded);
        }
        Ok(())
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

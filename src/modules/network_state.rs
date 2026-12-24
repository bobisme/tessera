//! Capability-checked operations shared by the interpreter and native bindings.
use super::{
    Capability, IoError,
    http::{self, HttpRequest},
    network::{
        Authority, ConnectTarget, Halt, Handle, Limits, MAX_BODY_BYTES, NetworkStream,
        NetworkTransport, Operation, Progress, ResolveTarget, Socket, SocketOwner, SocketScope,
        TIMEOUT, byte_limit, remaining,
    },
};
use std::{net::SocketAddr, time::Instant};

pub(super) enum NetworkGrant<'a> {
    Connect(&'a ConnectTarget),
    Listen(&'a SocketAddr),
    Resolve(&'a ResolveTarget),
}

/// One attempt at an operation. If it returns [`Halt::Wait`], the caller waits
/// and calls the same operation again, with the same arguments and `again`.
pub(crate) struct NetworkState<'a> {
    pub(super) transport: &'a mut dyn NetworkTransport,
    sockets: &'a mut SocketScope,
    pub(super) allowed: &'a dyn Fn(Capability, NetworkGrant<'_>) -> bool,
    owner: SocketOwner,
    task_deadline: Option<Instant>,
    earlier: Option<Operation>,
}

impl<'a> NetworkState<'a> {
    pub(super) fn new(
        transport: &'a mut dyn NetworkTransport,
        sockets: &'a mut SocketScope,
        allowed: &'a dyn Fn(Capability, NetworkGrant<'_>) -> bool,
        owner: SocketOwner,
        task_deadline: Option<Instant>,
        again: bool,
    ) -> Self {
        let earlier = sockets.resume(&owner.path, again);
        Self {
            transport,
            sockets,
            allowed,
            owner,
            task_deadline,
            earlier,
        }
    }

    /// The time for this operation, and what earlier attempts have done.
    pub(super) fn begin(&mut self) -> (Limits, Progress) {
        let (deadline, progress) = match self.earlier.take() {
            Some(operation) => (operation.deadline, operation.progress),
            None => (Instant::now() + TIMEOUT, Progress::Nothing),
        };
        let task = self.task_deadline;
        (Limits { deadline, task }, progress)
    }

    /// Keep the progress if the operation has to wait.
    pub(super) fn pause(&mut self, halt: Halt, limits: Limits, progress: Progress) -> Halt {
        if let Halt::Wait(_) = halt {
            self.sockets.wait(&self.owner.path, limits.deadline, progress);
        }
        halt
    }

    /// The end of an operation that blocks.
    pub(super) fn deadline(&self) -> Instant {
        let local = Instant::now() + TIMEOUT;
        self.task_deadline
            .map_or(local, |deadline| local.min(deadline))
    }

    fn require_authority(&self, handle: Handle) -> Result<&Authority, IoError> {
        let authority = self.sockets.authority(handle, &self.owner.path)?;
        let allowed = match authority {
            Authority::Connect(target) => {
                (self.allowed)(Capability::NetConnect, NetworkGrant::Connect(target))
            }
            Authority::Listen(endpoint) => {
                (self.allowed)(Capability::NetListen, NetworkGrant::Listen(endpoint))
            }
        };
        if !allowed {
            return Err(IoError::Denied);
        }
        Ok(authority)
    }

    pub(super) fn dial(
        &mut self,
        target: &ConnectTarget,
        deadline: Instant,
    ) -> Result<Box<dyn NetworkStream>, IoError> {
        if !(self.allowed)(Capability::NetConnect, NetworkGrant::Connect(target)) {
            return Err(IoError::Denied);
        }
        let stream = self.transport.connect(target, remaining(deadline)?)?;
        remaining(deadline)?;
        if stream.peer_addr()? != target.endpoint {
            return Err(IoError::Denied);
        }
        Ok(stream)
    }

    pub(crate) fn connect(&mut self, address: &str) -> Result<Handle, IoError> {
        let target = ConnectTarget::tcp(endpoint(address)?);
        self.sockets.check_capacity()?;
        let stream = self.dial(&target, self.deadline())?;
        self.sockets.insert(
            self.owner.clone(),
            Authority::Connect(target),
            Socket::Stream(stream),
        )
    }

    pub(crate) fn listen(&mut self, address: &str) -> Result<Handle, IoError> {
        let endpoint = endpoint(address)?;
        if !(self.allowed)(Capability::NetListen, NetworkGrant::Listen(&endpoint)) {
            return Err(IoError::Denied);
        }
        self.sockets.check_capacity()?;
        let deadline = self.deadline();
        let listener = self.transport.listen(endpoint, remaining(deadline)?)?;
        remaining(deadline)?;
        if listener.local_addr()? != endpoint {
            return Err(IoError::Denied);
        }
        self.sockets.insert(
            self.owner.clone(),
            Authority::Listen(endpoint),
            Socket::Listener(listener),
        )
    }

    pub(crate) fn accept(&mut self, handle: Handle) -> Result<Handle, Halt> {
        let (limits, _) = self.begin();
        let Authority::Listen(endpoint) = *self.require_authority(handle)? else {
            return Err(IoError::InvalidName.into());
        };
        self.sockets.check_capacity()?;
        let Socket::Listener(listener) = self.sockets.get(handle, &self.owner.path)? else {
            return Err(IoError::InvalidName.into());
        };
        if listener.local_addr()? != endpoint {
            return Err(IoError::Denied.into());
        }
        let descriptor = listener.descriptor();
        let accepted = limits.call(descriptor, false, |timeout| {
            listener.accept(timeout.unwrap_or_default())
        });
        let stream = accepted.map_err(|halt| self.pause(halt, limits, Progress::Nothing))?;
        if descriptor.is_none() {
            limits.blocking()?;
        }
        if stream.local_addr()? != endpoint {
            return Err(IoError::Denied.into());
        }
        Ok(self.sockets.insert(
            self.owner.clone(),
            Authority::Listen(endpoint),
            Socket::Stream(stream),
        )?)
    }

    pub(crate) fn read(&mut self, handle: Handle, limit: i64) -> Result<Vec<u8>, Halt> {
        let (limits, _) = self.begin();
        self.require_authority(handle)?;
        let Socket::Stream(stream) = self.sockets.get(handle, &self.owner.path)? else {
            return Err(IoError::InvalidName.into());
        };
        let mut bytes = [0; 8192];
        let limit = byte_limit(limit)?.min(bytes.len());
        if limit == 0 {
            return Ok(Vec::new());
        }
        match limits.read(stream.as_mut(), &mut bytes[..limit]) {
            Ok(count) => Ok(bytes[..count].to_vec()),
            Err(halt) => Err(self.pause(halt, limits, Progress::Nothing)),
        }
    }

    pub(crate) fn write(&mut self, handle: Handle, bytes: &[u8]) -> Result<(), Halt> {
        let (limits, progress) = self.begin();
        self.require_authority(handle)?;
        if bytes.len() > MAX_BODY_BYTES {
            return Err(IoError::LimitExceeded.into());
        }
        let Socket::Stream(stream) = self.sockets.get(handle, &self.owner.path)? else {
            return Err(IoError::InvalidName.into());
        };
        let mut sent = match progress {
            Progress::Write(_, sent) => sent,
            _ => 0,
        };
        let Err(halt) = limits.send(stream.as_mut(), [bytes, &[]], &mut sent) else {
            return Ok(());
        };
        if let Halt::Error(_) = halt {
            self.sockets.remove(handle, &self.owner.path)?;
        }
        Err(self.pause(halt, limits, Progress::Write(handle, sent)))
    }

    pub(crate) fn close(&mut self, handle: Handle) -> Result<(), IoError> {
        self.require_authority(handle)?;
        self.sockets.remove(handle, &self.owner.path)?;
        Ok(())
    }

    pub(crate) fn receive(
        &mut self,
        handle: Handle,
        limit: i64,
    ) -> Result<(HttpRequest, Handle), Halt> {
        let (limits, progress) = self.begin();
        let (authority, mut exchange) = match progress {
            Progress::Receive(authority, exchange) => (authority, exchange),
            _ => {
                if !matches!(self.require_authority(handle)?, Authority::Listen(_)) {
                    return Err(IoError::Denied.into());
                }
                let limit = byte_limit(limit)?;
                if !matches!(
                    self.sockets.get(handle, &self.owner.path)?,
                    Socket::Stream(_)
                ) {
                    return Err(IoError::InvalidName.into());
                }
                let (authority, Socket::Stream(stream)) =
                    self.sockets.remove(handle, &self.owner.path)?
                else {
                    unreachable!("checked stream")
                };
                (authority, http::receive(stream, limit, limits))
            }
        };
        let (request, reply) = match exchange.attempt() {
            Ok(received) => received,
            Err(halt) => {
                return Err(self.pause(halt, limits, Progress::Receive(authority, exchange)));
            }
        };
        let handle = self.sockets.insert(
            self.owner.clone(),
            authority,
            Socket::Reply(Box::new(reply)),
        )?;
        Ok((request, handle))
    }

    pub(crate) fn respond(
        &mut self,
        handle: Handle,
        status: i64,
        body: &[u8],
    ) -> Result<(), Halt> {
        let (limits, progress) = self.begin();
        let mut sending = match progress {
            Progress::Respond(sending) => sending,
            _ => {
                self.require_authority(handle)?;
                if !matches!(
                    self.sockets.get(handle, &self.owner.path)?,
                    Socket::Reply(_)
                ) {
                    return Err(IoError::InvalidName.into());
                }
                let (_, Socket::Reply(reply)) = self.sockets.remove(handle, &self.owner.path)?
                else {
                    unreachable!("checked reply")
                };
                reply.respond(status, body)?
            }
        };
        let result = sending.attempt(body, limits);
        result.map_err(|halt| self.pause(halt, limits, Progress::Respond(sending)))
    }
}

fn endpoint(input: &str) -> Result<SocketAddr, IoError> {
    let endpoint: SocketAddr = input.parse().map_err(|_| IoError::InvalidName)?;
    if endpoint.port() == 0 || endpoint.ip().is_unspecified() {
        return Err(IoError::InvalidName);
    }
    Ok(endpoint)
}

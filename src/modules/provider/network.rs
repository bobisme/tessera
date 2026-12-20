use super::{Capability, EffectBindings, EffectGrants, Outcome, ProviderError, missing};
use crate::modules::{
    IoError,
    http::{self, Destination, GetResult, HttpRequest, HttpResponse},
    network::{
        Authority, ConnectTarget, Handle, MAX_ADDRESSES, NetworkStream, NetworkTransport,
        ResolveTarget, Socket, SocketDeadline, SocketOwner, SocketScope, TIMEOUT, Timed,
        byte_limit, remaining,
    },
};
use crate::task::Path;
use std::collections::BTreeSet;
use std::{
    io::{self, Read, Write},
    net::{IpAddr, SocketAddr},
    time::Instant,
};

pub(crate) struct NetworkState<'a> {
    transport: &'a mut dyn NetworkTransport,
    sockets: &'a mut SocketScope,
    grants: [&'a EffectGrants; 3],
    restrictions: &'a [EffectGrants],
    task_ceiling: Option<&'a BTreeSet<Capability>>,
    owner: SocketOwner,
    task_deadline: Option<Instant>,
}

impl EffectBindings<'_> {
    pub(crate) fn network_call<T>(
        &mut self,
        capability: Capability,
        owner: SocketOwner,
        task_deadline: Option<&SocketDeadline>,
        operation: impl FnOnce(&mut NetworkState<'_>) -> Result<T, IoError>,
    ) -> Result<T, ProviderError> {
        let allowed = self.task_allows(capability);
        let deadline = if let Some(deadline) = task_deadline.filter(|_| allowed) {
            let host = Instant::now();
            // The enclosing deadline already authorized the clock. This
            // internal check does not hand clock authority to the child.
            let now = self.provider.monotonic_now()?;
            let mut refreshed = SocketDeadline::new(deadline.logical.clone(), &now, host)?;
            refreshed.intersect(deadline)?;
            Some(refreshed.host)
        } else {
            None
        };
        let mut state = NetworkState {
            transport: self
                .network
                .as_deref_mut()
                .ok_or_else(|| missing(capability))?,
            sockets: &mut self.sockets,
            grants: self.grants,
            restrictions: self.restrictions,
            task_ceiling: self.task_ceiling.as_ref(),
            owner,
            task_deadline: deadline,
        };
        let call = self
            .trace
            .as_deref_mut()
            .and_then(|trace| trace.call(capability, self.virtual_tick));
        // A logical operation may be denied without touching the provider
        // or may include multiple reads, writes, and redirects.
        let result = if !allowed {
            Err(IoError::Denied.into())
        } else if deadline.is_some_and(|at| remaining(at).is_err()) {
            Err(IoError::TimedOut.into())
        } else {
            operation(&mut state).map_err(ProviderError::from)
        };
        if let Some(call) = call {
            call.finish(Outcome::provider(&result));
        }
        result
    }

    pub(crate) fn close_task_sockets(&mut self, owner: &Path) {
        self.sockets.close_owner(owner);
    }

    pub(crate) fn close_scope_sockets(&mut self, scope: u64) {
        self.sockets.close_scope(scope);
    }
}

impl NetworkState<'_> {
    fn allows(&self, capability: Capability, check: impl Fn(&EffectGrants) -> bool) -> bool {
        self.task_ceiling
            .is_none_or(|rights| rights.contains(&capability))
            && self.grants.into_iter().chain(self.restrictions).all(check)
    }

    fn deadline(&self) -> Instant {
        let local = Instant::now() + TIMEOUT;
        self.task_deadline
            .map_or(local, |deadline| local.min(deadline))
    }

    fn require_authority(&self, handle: Handle) -> Result<&Authority, IoError> {
        let authority = self.sockets.authority(handle, &self.owner.path)?;
        let allowed = match authority {
            Authority::Connect(target) => self.allows(Capability::NetConnect, |grants| {
                grants.net_connect.contains(target)
            }),
            Authority::Listen(endpoint) => self.allows(Capability::NetListen, |grants| {
                grants.net_listen.contains(endpoint)
            }),
        };
        if !allowed {
            return Err(IoError::Denied);
        }
        Ok(authority)
    }

    pub(crate) fn resolve(&mut self, host: &str, port: i64) -> Result<Vec<SocketAddr>, IoError> {
        let port = u16::try_from(port)
            .ok()
            .filter(|port| *port != 0)
            .ok_or(IoError::InvalidName)?;
        if host.len() > 253 {
            return Err(IoError::InvalidName);
        }
        let host = match host.parse::<IpAddr>() {
            Ok(ip) => ip.to_string(),
            Err(_) => {
                let url::Host::Domain(host) =
                    url::Host::parse(host).map_err(|_| IoError::InvalidName)?
                else {
                    return Err(IoError::InvalidName);
                };
                host
            }
        };
        self.resolve_at(ResolveTarget { host, port }, self.deadline())
    }

    fn resolve_at(
        &mut self,
        target: ResolveTarget,
        deadline: Instant,
    ) -> Result<Vec<SocketAddr>, IoError> {
        if !self.allows(Capability::NetResolve, |grants| {
            grants.net_resolve.contains(&target)
        }) {
            return Err(IoError::Denied);
        }
        let mut output = [SocketAddr::from(([0, 0, 0, 0], 0)); MAX_ADDRESSES];
        let count = self
            .transport
            .resolve(&target, &mut output, remaining(deadline)?)?;
        remaining(deadline)?;
        let output = output.get(..count).ok_or(IoError::LimitExceeded)?;
        if output.iter().any(|address| address.port() != target.port) {
            return Err(IoError::Denied);
        }
        if output.is_empty() {
            return Err(IoError::NotFound);
        }
        Ok(output.to_vec())
    }

    fn dial(
        &mut self,
        target: &ConnectTarget,
        deadline: Instant,
    ) -> Result<Box<dyn NetworkStream>, IoError> {
        if !self.allows(Capability::NetConnect, |grants| {
            grants.net_connect.contains(target)
        }) {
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
        if !self.allows(Capability::NetListen, |grants| {
            grants.net_listen.contains(&endpoint)
        }) {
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

    pub(crate) fn accept(&mut self, handle: Handle) -> Result<Handle, IoError> {
        let Authority::Listen(endpoint) = *self.require_authority(handle)? else {
            return Err(IoError::InvalidName);
        };
        self.sockets.check_capacity()?;
        let deadline = self.deadline();
        let Socket::Listener(listener) = self.sockets.get(handle, &self.owner.path)? else {
            return Err(IoError::InvalidName);
        };
        if listener.local_addr()? != endpoint {
            return Err(IoError::Denied);
        }
        let stream = listener.accept(remaining(deadline)?)?;
        remaining(deadline)?;
        if stream.local_addr()? != endpoint {
            return Err(IoError::Denied);
        }
        self.sockets.insert(
            self.owner.clone(),
            Authority::Listen(endpoint),
            Socket::Stream(stream),
        )
    }

    pub(crate) fn read(&mut self, handle: Handle, limit: i64) -> Result<Vec<u8>, IoError> {
        self.require_authority(handle)?;
        let deadline = self.deadline();
        let Socket::Stream(stream) = self.sockets.get(handle, &self.owner.path)? else {
            return Err(IoError::InvalidName);
        };
        let mut bytes = [0; 8192];
        let limit = byte_limit(limit)?.min(bytes.len());
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut timed = Timed(stream.as_mut(), deadline);
        loop {
            match timed.read(&mut bytes[..limit]) {
                Ok(count) => return Ok(bytes[..count].to_vec()),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.into()),
            }
        }
    }

    pub(crate) fn write(&mut self, handle: Handle, bytes: &[u8]) -> Result<(), IoError> {
        self.require_authority(handle)?;
        if bytes.len() > super::super::MAX_BODY_BYTES {
            return Err(IoError::LimitExceeded);
        }
        let deadline = self.deadline();
        let Socket::Stream(stream) = self.sockets.get(handle, &self.owner.path)? else {
            return Err(IoError::InvalidName);
        };
        let mut timed = Timed(stream.as_mut(), deadline);
        if let Err(error) = timed.write_all(bytes).and_then(|()| timed.flush()) {
            self.sockets.remove(handle, &self.owner.path)?;
            return Err(error.into());
        }
        Ok(())
    }

    pub(crate) fn close(&mut self, handle: Handle) -> Result<(), IoError> {
        self.require_authority(handle)?;
        self.sockets.remove(handle, &self.owner.path)?;
        Ok(())
    }

    pub(crate) fn get(&mut self, url: &str, limit: i64) -> Result<HttpResponse, IoError> {
        let limit = byte_limit(limit)?;
        let deadline = self.deadline();
        let mut destination = Destination::parse(url, None)?;
        for hop in 0..=http::MAX_REDIRECTS {
            let endpoints = match destination.host.parse::<IpAddr>() {
                Ok(ip) => vec![SocketAddr::from((ip, destination.port))],
                Err(_) => self.resolve_at(
                    ResolveTarget {
                        host: destination.host.clone(),
                        port: destination.port,
                    },
                    deadline,
                )?,
            };
            // Choose the first address authorized by every participant.
            // Nothing after dial (including partial I/O) retries the request.
            let target = endpoints
                .into_iter()
                .map(|endpoint| ConnectTarget {
                    endpoint,
                    host: destination.host.clone(),
                    scheme: destination.scheme,
                })
                .find(|target| {
                    self.allows(Capability::NetConnect, |grants| {
                        grants.net_connect.contains(target)
                    })
                })
                .ok_or(IoError::Denied)?;
            let mut stream = self.dial(&target, deadline)?;
            match http::get(stream.as_mut(), &destination, limit, deadline)? {
                GetResult::Response(response) => return Ok(response),
                GetResult::Redirect(location) => {
                    if hop == http::MAX_REDIRECTS {
                        return Err(IoError::LimitExceeded);
                    }
                    destination = Destination::parse(&location, Some(&destination.url))?;
                }
            }
        }
        unreachable!("the final hop cannot continue")
    }

    pub(crate) fn receive(
        &mut self,
        handle: Handle,
        limit: i64,
    ) -> Result<(HttpRequest, Handle), IoError> {
        if !matches!(self.require_authority(handle)?, Authority::Listen(_)) {
            return Err(IoError::Denied);
        }
        let limit = byte_limit(limit)?;
        if !matches!(
            self.sockets.get(handle, &self.owner.path)?,
            Socket::Stream(_)
        ) {
            return Err(IoError::InvalidName);
        }
        let (authority, Socket::Stream(stream)) = self.sockets.remove(handle, &self.owner.path)?
        else {
            unreachable!("checked stream")
        };
        let (request, reply) = http::receive(stream, limit, self.deadline())?;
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
    ) -> Result<(), IoError> {
        self.require_authority(handle)?;
        if !matches!(
            self.sockets.get(handle, &self.owner.path)?,
            Socket::Reply(_)
        ) {
            return Err(IoError::InvalidName);
        }
        let (_, Socket::Reply(reply)) = self.sockets.remove(handle, &self.owner.path)? else {
            unreachable!("checked reply")
        };
        reply.respond(status, body, self.deadline())
    }
}

fn endpoint(input: &str) -> Result<SocketAddr, IoError> {
    let endpoint: SocketAddr = input.parse().map_err(|_| IoError::InvalidName)?;
    if endpoint.port() == 0 || endpoint.ip().is_unspecified() {
        return Err(IoError::InvalidName);
    }
    Ok(endpoint)
}

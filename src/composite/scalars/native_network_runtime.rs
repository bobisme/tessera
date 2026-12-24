use self::{
    network::{Halt, NetworkScheme, SocketDeadline, SocketOwner, remaining},
    network_state::{NetworkGrant, NetworkState},
};

/// If there is always a task that can run, the sockets of waiting tasks are
/// looked at after this many turns. The interpreter does the same.
pub(crate) const TURNS_PER_LOOK: u32 = 64;

impl PackageCeiling {
    fn network_allows(&self, grant: &NetworkGrant<'_>) -> bool {
        match *grant {
            NetworkGrant::Connect(target) => {
                let addr = target.endpoint.to_string();
                let scheme = match target.scheme {
                    NetworkScheme::Tcp => "tcp",
                    NetworkScheme::Http => "http",
                    NetworkScheme::Https => "https",
                };
                self.net_connect.contains(&(scheme, &target.host, &addr))
            }
            NetworkGrant::Listen(endpoint) => {
                self.net_listen.contains(&endpoint.to_string().as_str())
            }
            NetworkGrant::Resolve(target) => {
                self.net_resolve.contains(&(&target.host, target.port))
            }
        }
    }
}

impl Bindings<'_> {
    /// Attempt an operation, `again` if its last attempt had to wait.
    pub(crate) fn network_call<T>(
        &mut self,
        capability: Capability,
        owner: SocketOwner,
        deadline: Option<Instant>,
        again: bool,
        site: Site,
        operation: impl FnOnce(&mut NetworkState<'_>) -> Result<T, Halt>,
    ) -> Result<Result<T, Halt>, NativeFailure> {
        if !self.task_allows(capability) {
            return Ok(Err(IoError::Denied.into()));
        }
        let deadline = if let Some(deadline) = deadline {
            let host = std::time::Instant::now();
            let now = self
                .provider
                .monotonic_now()
                .map_err(|failure| failure.at_site(site))?;
            let deadline = SocketDeadline::new(deadline, &now, host)
                .map_err(|failure| failure.at_site(site))?;
            // A task whose socket is always ready never waits, so nothing else
            // would end it.
            if !again && remaining(deadline.host).is_err() {
                return Ok(Err(IoError::TimedOut.into()));
            }
            Some(deadline.host)
        } else {
            None
        };
        let rights = self.task_rights.as_ref();
        let allowed = |capability: Capability, grant: NetworkGrant<'_>| {
            rights.is_none_or(|rights| rights.contains(capability.name()))
                && self.grants.network.allows(&grant)
                && self
                    .packages
                    .iter()
                    .all(|ceiling| ceiling.network_allows(&grant))
        };
        let transport = self.provider.network().ok_or_else(|| {
            site.fail(
                FailureClass::MissingProvider,
                format!("no provider bound for {}", capability.name()),
            )
            .with_target("provider")
        })?;
        let sockets = &mut self.sockets;
        let mut state =
            NetworkState::new(transport, sockets, &allowed, owner, deadline, again);
        Ok(operation(&mut state))
    }

    /// The task will not attempt the operation again that it was waiting in.
    pub(crate) fn abandon_network_call(&mut self, path: &crate::task::Path) {
        self.sockets.abandon(path);
    }

    pub(crate) fn close_task_sockets(&mut self, path: &crate::task::Path) {
        self.sockets.close_owner(path);
    }

    pub(crate) fn close_scope_sockets(&mut self, scope: u64) {
        self.sockets.close_scope(scope);
    }
}

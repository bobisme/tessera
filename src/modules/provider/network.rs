use super::{Capability, EffectBindings, Outcome, ProviderError, missing};
use crate::modules::{
    IoError,
    network::{SocketDeadline, SocketOwner, remaining},
    network_state::{NetworkGrant, NetworkState},
};
use crate::task::Path;
use std::time::Instant;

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
        let authority = |capability, grant: NetworkGrant<'_>| {
            self.task_ceiling
                .as_ref()
                .is_none_or(|rights| rights.contains(&capability))
                && self
                    .grants
                    .into_iter()
                    .chain(self.restrictions)
                    .all(|rights| match grant {
                        NetworkGrant::Connect(target) => rights.net_connect.contains(target),
                        NetworkGrant::Listen(endpoint) => rights.net_listen.contains(endpoint),
                        NetworkGrant::Resolve(target) => rights.net_resolve.contains(target),
                    })
        };
        let mut state = NetworkState {
            transport: self
                .network
                .as_deref_mut()
                .ok_or_else(|| missing(capability))?,
            sockets: &mut self.sockets,
            allowed: &authority,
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

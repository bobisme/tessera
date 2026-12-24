use super::{Capability, EffectBindings, Outcome, ProviderError, missing};
use crate::modules::{
    IoError,
    network::{Halt, SocketDeadline, SocketOwner, SocketWait, remaining},
    network_state::{NetworkGrant, NetworkState},
};
use crate::task::Path;
use std::time::Instant;

impl EffectBindings<'_> {
    /// Attempt an operation, `again` if its last attempt had to wait. Return
    /// what it waits for if it has no result yet.
    pub(crate) fn network_call<T>(
        &mut self,
        capability: Capability,
        owner: SocketOwner,
        task_deadline: Option<&SocketDeadline>,
        again: bool,
        operation: impl FnOnce(&mut NetworkState<'_>) -> Result<T, Halt>,
    ) -> Result<Result<T, SocketWait>, ProviderError> {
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
        let paused = self.paused_calls.remove(&owner.path).filter(|_| again);
        let task = owner.path.clone();
        let mut state = NetworkState::new(
            self.network
                .as_deref_mut()
                .ok_or_else(|| missing(capability))?,
            &mut self.sockets,
            &authority,
            owner,
            deadline,
            again,
        );
        let tick = self.virtual_tick;
        let call = (self.trace.as_deref_mut()).and_then(|trace| match paused {
            Some(paused) => Some(trace.resume(paused, tick)),
            // Another attempt at a call that was not sampled.
            None if again => None,
            None => trace.call(capability, tick),
        });
        // A logical operation may be denied without touching the provider
        // or may include multiple reads, writes, and redirects.
        let result = if !allowed {
            Err(IoError::Denied.into())
        } else if !again && deadline.is_some_and(|at| remaining(at).is_err()) {
            // A task whose socket is always ready never waits, so nothing else
            // would end it.
            Err(IoError::TimedOut.into())
        } else {
            match operation(&mut state) {
                Err(Halt::Wait(wait)) => {
                    if let Some(call) = call {
                        self.paused_calls.insert(task, call.pause());
                    }
                    return Ok(Err(wait));
                }
                Err(Halt::Error(error)) => Err(error.into()),
                Ok(value) => Ok(value),
            }
        };
        if let Some(call) = call {
            call.finish(Outcome::provider(&result));
        }
        result.map(Ok)
    }

    /// The task will not attempt the operation again that it was waiting in.
    pub(crate) fn abandon_network_call(&mut self, owner: &Path) {
        self.paused_calls.remove(owner);
        self.sockets.abandon(owner);
    }

    pub(crate) fn close_task_sockets(&mut self, owner: &Path) {
        self.paused_calls.remove(owner);
        self.sockets.close_owner(owner);
    }

    pub(crate) fn close_scope_sockets(&mut self, scope: u64) {
        self.sockets.close_scope(scope);
    }
}

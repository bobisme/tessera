//! Network operations for generated Rust futures. The rules are those of the
//! interpreter; see `tasks/sockets.rs`.
use super::*;
use crate::{
    modules::{
        IoError, TURNS_PER_LOOK,
        network::{Halt, SocketOwner, SocketWait, block, wait_for},
        network_state::NetworkState,
    },
    time_values::Duration,
};

/// Sockets that tasks wait for.
#[derive(Default)]
pub(super) struct Sockets {
    /// By the timer that ends the wait at the latest. If that is no longer
    /// pending, the wait has ended.
    waits: BTreeMap<Timer, SocketWait>,
    /// How often tasks took turns since the last look.
    turns: u32,
    /// Scopes whose owners wait for a socket.
    pub(super) owners: Vec<u64>,
}

impl<'a, 'p: 'a> Context<'a, 'p> {
    /// Call a network operation. If the task is cancelled while it waits, that
    /// ends the operation before anything is released.
    pub(in crate::scalar) async fn network<T>(
        &self,
        capability: Capability,
        receives: bool,
        site: Site,
        operation: impl FnMut(&mut NetworkState<'_>) -> std::result::Result<T, Halt>,
    ) -> Result<std::result::Result<T, IoError>> {
        let result = self.finish(capability, receives, site, operation).await;
        if !matches!(result, Ok(Ok(_))) {
            let runtime = self.runtime();
            let state = runtime.scheduler.borrow();
            let mut binding = runtime.binding.borrow_mut();
            binding.abandon_network_call(&state.actor.path);
        }
        result
    }

    /// Attempt an operation until it has a result. A child parks when it has
    /// to wait, and a scope owner runs its children meanwhile.
    async fn finish<T>(
        &self,
        capability: Capability,
        receives: bool,
        site: Site,
        mut operation: impl FnMut(&mut NetworkState<'_>) -> std::result::Result<T, Halt>,
    ) -> Result<std::result::Result<T, IoError>> {
        let mut again = false;
        loop {
            let mut attempt = || self.attempt(capability, again, site, &mut operation);
            let result = if receives {
                self.interruptible(false, attempt, |result| matches!(result, Ok(Ok(_))))?
            } else {
                attempt()
            };
            let wait = match result? {
                Ok(value) => return Ok(Ok(value)),
                Err(Halt::Error(error)) => return Ok(Err(error)),
                Err(Halt::Wait(wait)) => wait,
            };
            if let Err(error) = self.wait_for_socket(wait, receives, site).await? {
                return Ok(Err(error));
            }
            again = true;
        }
    }

    fn attempt<T>(
        &self,
        capability: Capability,
        again: bool,
        site: Site,
        operation: impl FnOnce(&mut NetworkState<'_>) -> std::result::Result<T, Halt>,
    ) -> Result<std::result::Result<T, Halt>> {
        let runtime = self.runtime();
        let (owner, deadline) = {
            let state = runtime.scheduler.borrow();
            (
                SocketOwner {
                    path: state.actor.path.clone(),
                    scope: state.scope(),
                },
                state.deadline.clone(),
            )
        };
        let mut binding = runtime.binding.borrow_mut();
        binding.network_call(capability, owner, deadline, again, site, operation)
    }

    /// Wait until the socket is ready, or the operation gives up.
    async fn wait_for_socket(
        &self,
        wait: SocketWait,
        receives: bool,
        site: Site,
    ) -> Result<std::result::Result<(), IoError>> {
        let runtime = self.runtime();
        let (running, owned) = {
            let state = runtime.scheduler.borrow();
            (state.actor.running, state.actor.owned)
        };
        let Some(scope) = owned.or(running.map(|Ticket(scope, _)| scope)) else {
            // No task has a deadline here either.
            let blocked = || block(wait, None);
            return if receives {
                self.interruptible(false, blocked, |result| result.is_ok())
            } else {
                Ok(blocked())
            };
        };
        let left = wait
            .deadline
            .saturating_duration_since(std::time::Instant::now());
        let left = Duration::from_nanos(left.as_nanos().try_into().unwrap_or(i64::MAX));
        let deadline = (self.task_clock(site)?)
            .checked_add(left)
            .map_err(at(site))?;
        let timer = {
            let mut state = runtime.scheduler.borrow_mut();
            let timer = state.next_timer;
            state.next_timer += 1;
            state.timers.insert(timer, (scope, deadline.clone()));
            state.sockets.waits.insert(timer, wait);
            timer
        };
        // The first request to stop does not end a write that has begun.
        if owned.is_some() {
            let goes_on = {
                let mut state = runtime.scheduler.borrow_mut();
                state.sockets.owners.push(scope);
                let goes_on = state.actor.goes_on;
                state.actor.goes_on |= !receives;
                goes_on
            };
            let waited = self.drive_until(scope, timer, &deadline, site);
            let mut state = runtime.scheduler.borrow_mut();
            state.sockets.owners.pop();
            state.actor.goes_on = goes_on;
            state.timers.remove(&timer);
            drop(state);
            waited?;
        } else {
            if !receives {
                runtime.scheduler.borrow_mut().actor.on_stop = Some(OnStop::GoOn);
            }
            self.park(Park::Sleep(timer)).await?;
        }
        self.check()?;
        Ok(Ok(()))
    }

    /// Run the children of `scope` until `timer` is due at `deadline`, or
    /// earlier because of its socket.
    fn drive_until(&self, scope: u64, timer: Timer, deadline: &Instant, site: Site) -> Result<()> {
        let until = Some(deadline);
        let runtime = self.runtime();
        loop {
            self.admit_timers(scope, Idle::Return, until, site)?;
            if !runtime.scheduler.borrow().timers.contains_key(&timer) {
                return Ok(());
            }
            if self.turn(scope, Idle::Return, until, site)? {
                self.check()?;
            } else {
                self.admit_timers(scope, Idle::Timer(timer), until, site)?;
            }
        }
    }

    /// If there is always a task that can run, look at the sockets now and
    /// then.
    pub(super) fn count_turn(&self, site: Site) -> Result<()> {
        let runtime = self.runtime();
        {
            let mut state = runtime.scheduler.borrow_mut();
            if state.sockets.waits.is_empty() {
                return Ok(());
            }
            state.sockets.turns += 1;
            if state.sockets.turns < TURNS_PER_LOOK {
                return Ok(());
            }
        }
        let now = self.task_clock(site)?;
        self.look_at_sockets(&now, site).map(|_| ())
    }

    /// Wait until a socket is ready, or until `end`. The tasks wake with the
    /// next timers. Return false if no task waits for a socket.
    pub(super) fn look_at_sockets(&self, end: &Instant, site: Site) -> Result<bool> {
        let runtime = self.runtime();
        let (timers, sockets): (Vec<_>, Vec<_>) = {
            let state = &mut *runtime.scheduler.borrow_mut();
            let (waits, timers) = (&mut state.sockets.waits, &state.timers);
            waits.retain(|timer, _| timers.contains_key(timer));
            state.sockets.turns = 0;
            state.sockets.waits.iter().unzip()
        };
        if timers.is_empty() {
            return Ok(false);
        }
        let now = self.task_clock(site)?;
        let limit = if now.reached(end).map_err(at(site))? {
            std::time::Duration::ZERO
        } else {
            let left = end.since(&now).map_err(at(site))?;
            std::time::Duration::from_nanos(left.as_nanos().unsigned_abs())
        };
        let ready = wait_for(&sockets, limit);
        let mut state = runtime.scheduler.borrow_mut();
        for (timer, _) in timers.iter().zip(ready).filter(|(_, ready)| *ready) {
            state.sockets.waits.remove(timer);
            state.ready.push(*timer);
        }
        Ok(true)
    }
}

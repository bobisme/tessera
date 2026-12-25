//! `std.task.bracket` for generated Rust futures. The rules are those of the
//! interpreter; see `tasks/brackets.rs`.
use super::*;
use crate::{modules::stop, task::Guard};
use std::cell::Cell;

/// What applied to the task before it began to release something.
pub(super) struct Shield {
    previous: Option<u64>,
    deadline: Option<Instant>,
    intake: Option<u64>,
}

pub(super) fn is_cancelled(failure: &NativeFailure) -> bool {
    failure.site.operation == "task.cancelled"
}

impl Scheduler<'_> {
    /// Ignore cancellation from outside, and inherited deadlines. Scopes
    /// opened since `first` still cancel their own children: the number of the
    /// next scope when the release began, also after its task was parked.
    pub(super) fn raise_shield(&mut self, first: u64) -> Shield {
        let previous = self.actor.shield.replace(first);
        self.actor.releases += 1;
        let deadline = self.deadline.take();
        if previous.is_none() {
            self.actor.suspended_deadline = deadline.clone();
        }
        Shield {
            previous,
            deadline,
            intake: self.actor.intake.take(),
        }
    }

    pub(super) fn lower_shield(&mut self, shield: Shield) {
        self.actor.shield = shield.previous;
        self.actor.releases -= 1;
        self.deadline = shield.deadline;
        self.actor.intake = shield.intake;
        if shield.previous.is_none() {
            self.actor.suspended_deadline = None;
        }
        // Tasks that the release started and did not join are ordinary now.
        if let Some(id) = self.actor.owned {
            let intake = self.actor.intake;
            let protects = shield.previous.is_some_and(|first| id < first);
            let scope = self.scopes.get_mut(&id).unwrap();
            scope.end_release(self.actor.releases, protects, intake);
        }
    }

    /// Whether the current task releases something while children that it
    /// started before in `scope` can still be cancelled. A release that yields
    /// can also drive a scope that its task does not own.
    pub(super) fn has_older_children(&self, scope: u64) -> bool {
        self.actor.owned == Some(scope)
            && self.actor.shield.is_some_and(|first| scope < first)
            && self.scopes[&scope].has_older()
    }

    /// The running task and the tasks that wait for it, innermost first, as
    /// far as cancelling one stops the current operation.
    pub(super) fn cancelling_ancestors(&self) -> impl Iterator<Item = Ticket> + '_ {
        let first = self.actor.running.filter(|_| self.actor.shield.is_none());
        std::iter::successors(first, |Ticket(scope, slot)| {
            if self.scopes[scope].shielded(*slot) {
                return None;
            }
            self.parents.get(scope).copied()
        })
    }

    /// Whether cancelling the whole program stops the current operation.
    pub(super) fn interruptible(&self) -> bool {
        self.actor.shield.is_none()
            && self
                .cancelling_ancestors()
                .last()
                .is_none_or(|Ticket(scope, slot)| !self.scopes[&scope].shielded(slot))
    }

    /// Cancel the groups of the jobs that were cancelled. Return the scopes
    /// with jobs to drop.
    fn cancel_groups(&mut self) -> Vec<u64> {
        let mut dropped = Vec::new();
        let mut next = self.scopes.first_key_value().map(|(&id, _)| id);
        while let Some(id) = next {
            let scope = self.scopes.get_mut(&id).unwrap();
            let mut groups: Vec<_> = scope
                .take_unwound()
                .into_iter()
                .filter_map(|job| job.group)
                .collect();
            if !scope.cancelled_jobs().is_empty() {
                dropped.push(id);
                groups.extend(scope.cancelled_jobs().iter().filter_map(|job| job.2.group));
            }
            for group in groups {
                self.scopes.get_mut(&group).unwrap().cancel_all();
            }
            // A group has a higher ID than the scope of its owner.
            next = self.scopes.range(id + 1..).next().map(|(&id, _)| id);
        }
        dropped
    }

    /// Whether a task in this group, or in a group below it, is on the call
    /// stack.
    fn running_below(&self, group: u64) -> bool {
        let mut below = vec![group];
        for (&id, inner) in self.groups.range(group + 1..) {
            if inner.owner.is_some_and(|owner| below.contains(&owner.0)) {
                below.push(id);
            }
        }
        below.iter().any(|id| self.scopes[id].has_running())
    }

    /// Pick one task below `root` that waits, and make its wait fail.
    fn fail_one_wait(&mut self, root: u64) -> bool {
        let scopes = self.dispatch_scopes(root);
        self.stuck = scopes.into_iter().rev().find_map(|id| {
            let slot = self.scopes.get_mut(&id)?.interrupt_wait()?;
            Some(Ticket(id, slot))
        });
        self.stuck.is_some()
    }
}

impl<'a, 'p: 'a> Context<'a, 'p> {
    /// Nothing below a cancelled job may run any more, except to release
    /// something. Settle that before each dispatch.
    pub(super) fn settle_cancelled(&self) {
        let runtime = self.runtime();
        let dropped = runtime.scheduler.borrow_mut().cancel_groups();
        for id in dropped {
            {
                // Dropping a job drops its groups, and the scopes in them.
                let state = runtime.scheduler.borrow();
                let Some(scope) = state.scopes.get(&id) else {
                    continue;
                };
                let mut groups = scope.cancelled_jobs().iter().filter_map(|job| job.2.group);
                if groups.any(|group| state.running_below(group)) {
                    continue; // That task stops at its next wait.
                }
            }
            self.drop_cancelled_into(id);
        }
    }

    /// Drop the cancelled children of a scope, and record what fails in it.
    pub(super) fn drop_cancelled_into(&self, id: u64) {
        for failure in self.drain_cancelled(id) {
            let runtime = self.runtime();
            let mut state = runtime.scheduler.borrow_mut();
            state.scopes.get_mut(&id).unwrap().cleanup_failed(failure);
        }
    }

    /// Run the children of a scope or group until none is left. Return the
    /// failures of dropping cancelled children, and whether the owner was
    /// cancelled meanwhile. A stop does not end this wait, because the owner
    /// may have an item. It does cancel the children of an intake.
    pub(super) fn finish_children(&self, id: u64, site: Site) -> (Vec<NativeFailure>, bool) {
        let runtime = self.runtime();
        let mut cleanup = self.drain_cancelled(id);
        let mut shield = None;
        let mut cancelled = false;
        let mut stopped = runtime.scheduler.borrow().scopes[&id].failed();
        let goes_on = {
            let actor = &mut runtime.scheduler.borrow_mut().actor;
            std::mem::replace(&mut actor.goes_on, true)
        };
        while runtime.scheduler.borrow().scopes[&id].unfinished() {
            let turn = self.turn(id, Idle::NextTimer, None, site);
            let mut state = runtime.scheduler.borrow_mut();
            let failure = match turn {
                Ok(true) => None,
                // Only releases are left, and one of them can never go on.
                Ok(false) if stopped && state.fail_one_wait(id) => None,
                Ok(false) => Some(deadlock(site)),
                Err(failure) if is_cancelled(&failure) => {
                    // The owner stops, but not before its children.
                    state.scopes.get_mut(&id).unwrap().cancel_all();
                    let first = state.next_scope;
                    shield.get_or_insert_with(|| state.raise_shield(first));
                    cancelled = true;
                    None
                }
                Err(failure) => Some(failure),
            };
            if let Some(failure) = failure {
                let scope = state.scopes.get_mut(&id).unwrap();
                scope.owner_failed(failure);
                // Cancelled children get one chance to release what they hold.
                if std::mem::replace(&mut stopped, true) {
                    scope.abandon();
                } else {
                    scope.cancel_all();
                }
            }
            drop(state);
            cleanup.extend(self.drain_cancelled(id));
        }
        let mut state = runtime.scheduler.borrow_mut();
        state.actor.goes_on = goes_on;
        if let Some(shield) = shield {
            state.lower_shield(shield);
        }
        (cleanup, cancelled)
    }

    /// Run `body`, then always `release`, which reads from `ended` how the
    /// body ended.
    pub(in crate::scalar) async fn bracket(
        &self,
        site: Site,
        ended: &Cell<Scalar>,
        body: impl Future<Output = Result<Scalar>>,
        release: impl Future<Output = Result<Scalar>>,
    ) -> Result<Scalar> {
        let runtime = self.runtime();
        let _held = stop::hold();
        let mut body = pin!(body);
        let result = poll_fn(|context| {
            let polled = body.as_mut().poll(context);
            if polled.is_pending() {
                let actor = &mut runtime.scheduler.borrow_mut().actor;
                if actor.guard == Guard::None {
                    actor.guard = Guard::Open;
                }
            }
            polled
        })
        .await;
        #[cfg(tessera_simulation)]
        if result.is_err() {
            // Nothing more can run if the whole program has stopped.
            self.with_binding(|binding| binding.provider.check_simulation())
                .map_err(at(site))?;
        }
        ended.set(Scalar::Result(match &result {
            Ok(value) => Ok(value.clone().into()),
            Err(failure) => Err(Scalar::Bool(is_cancelled(failure)).into()),
        }));
        let first = runtime.scheduler.borrow().next_scope;
        let mut release = pin!(release);
        let released = poll_fn(|context| {
            let shield = runtime.scheduler.borrow_mut().raise_shield(first);
            let polled = release.as_mut().poll(context);
            let mut state = runtime.scheduler.borrow_mut();
            if polled.is_pending() {
                state.actor.guard = Guard::Releasing;
                state.actor.on_stop.get_or_insert(OnStop::GoOn);
            }
            state.lower_shield(shield);
            polled
        })
        .await;
        match (result, released) {
            // The task may have been cancelled during the release, also with
            // the group that it is part of. Say so to the brackets around this
            // one, as the ticket does.
            (Ok(value), Ok(_)) => {
                runtime.scheduler.borrow_mut().cancel_groups();
                self.check().map(|()| value)
            }
            (result, Ok(_)) => result,
            (Err(mut failure), Err(release))
                if !is_cancelled(&failure) && !is_cancelled(&release) =>
            {
                failure.push_cleanup(release);
                Err(failure)
            }
            (_, Err(failure)) => Err(failure),
        }
    }
}

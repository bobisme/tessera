//! `std.task.bracket`. Its release always runs once its body has started, and
//! cannot be cancelled. A cancelled child with an open bracket is not dropped:
//! its job goes on in its scope, like any other task, until everything it
//! holds has been released. Its scope ends after that.
use super::super::{Evaluation, Exit, Plan, Scalar, Step, TaskPair};
use super::{Tasks, deadlock};
use crate::ExecutionFailure;
use crate::modules::{Held, SocketDeadline, stop};
use crate::observe::coverage::ScalarEvent;

/// How the body of a bracket ended, and the step where it was cancelled.
pub(super) struct Ended {
    result: Result<Scalar, Exit>,
    cancelled_at: Option<usize>,
    /// The first scope that the release can open.
    pub(super) first: u64,
    _held: Option<Held>,
}

impl Default for Ended {
    fn default() -> Self {
        Self {
            result: Ok(Scalar::Unit),
            cancelled_at: None,
            first: 0,
            _held: None,
        }
    }
}

/// What applied to the task before it began to release something.
pub(super) struct Shield {
    previous: Option<u64>,
    network_deadline: Option<SocketDeadline>,
    intake: Option<u64>,
}

impl Tasks {
    /// Ignore cancellation from outside, and inherited deadlines. Scopes
    /// opened since `first` still cancel their own children: the number of the
    /// next scope when the release began, also after its task was parked.
    pub(super) fn raise_shield(&mut self, first: u64) -> Shield {
        let previous = self.actor.shield.replace(first);
        self.actor.releases += 1;
        let network_deadline = self.network_deadline.take();
        if previous.is_none() {
            self.actor.suspended_deadline = network_deadline.clone();
        }
        Shield {
            previous,
            network_deadline,
            intake: self.actor.intake.take(),
        }
    }

    pub(super) fn lower_shield(&mut self, shield: Shield) {
        self.actor.shield = shield.previous;
        self.actor.releases -= 1;
        self.network_deadline = shield.network_deadline;
        self.actor.intake = shield.intake;
        if shield.previous.is_none() {
            self.actor.suspended_deadline = None;
        }
        // Tasks that the release started and did not join are ordinary now.
        if let Some(id) = self.actor.owned_scope {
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
        self.actor.owned_scope == Some(scope)
            && self.actor.shield.is_some_and(|first| scope < first)
            && self.scopes[&scope].has_older()
    }

    /// Whether a job that was cancelled must stop at its current wait.
    pub(super) fn take_unwind(&mut self) -> bool {
        self.intake_ended() || self.actor.shield.is_none() && std::mem::take(&mut self.actor.unwind)
    }

    /// Whether a task in this group, or in a group below it, is on the call
    /// stack. A task that yields can run its siblings on top of itself.
    fn running_below(&self, group: u64) -> bool {
        let mut below = vec![group];
        for (&id, inner) in self.groups.range(group + 1..) {
            if inner.owner().is_some_and(|scope| below.contains(&scope)) {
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
            Some((id, slot))
        });
        self.stuck.is_some()
    }

    /// The running task and the tasks that wait for it, innermost first, as
    /// far as cancelling one stops the current operation.
    pub(super) fn cancelling_ancestors(&self) -> impl Iterator<Item = (u64, usize)> + '_ {
        let first = self.actor.running.filter(|_| self.actor.shield.is_none());
        std::iter::successors(first, |(scope, slot)| {
            if self.scopes[scope].shielded(*slot) {
                return None;
            }
            self.scope_parents.get(scope).copied()
        })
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

    /// Whether cancelling the whole program stops the current operation.
    pub(super) fn interruptible(&self) -> bool {
        self.actor.shield.is_none()
            && self
                .cancelling_ancestors()
                .last()
                .is_none_or(|(scope, slot)| !self.scopes[&scope].shielded(slot))
    }
}

impl Plan {
    /// Nothing below a cancelled job may run any more, except to release
    /// something. An owner that holds something stops its group on its next
    /// turn, and a job may be cancelled where it cannot be dropped, such as
    /// when a release ends. So settle all of that before each dispatch.
    pub(super) fn settle_cancelled(&self, run: &mut Evaluation<'_, '_, '_>) {
        for id in run.tasks.cancel_groups() {
            // Dropping a job drops its groups, and the scopes in them.
            let Some(scope) = run.tasks.scopes.get(&id) else {
                continue;
            };
            let Some((_, _, job)) = scope.cancelled_jobs().first() else {
                continue;
            };
            let step = job.body.steps.end;
            let mut groups = scope.cancelled_jobs().iter().filter_map(|job| job.2.group);
            if groups.any(|group| run.tasks.running_below(group)) {
                continue; // That task stops at its next wait.
            }
            for failure in Self::drop_cancelled(id, &self.steps[step], run) {
                let scope = run.tasks.scopes.get_mut(&id).unwrap();
                scope.cleanup_failed(failure);
            }
        }
    }

    pub(super) fn eval_bracket<const RECORD: bool>(
        &self,
        bracket: &TaskPair,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        let [body, release] = &bracket.blocks;
        let held = stop::hold();
        let result = self.eval_boundary::<RECORD>(body, run, record);
        let ended = Self::begin_release(bracket, held, result, run)?;
        let shield = run.tasks.raise_shield(ended.first);
        let released = self.eval_boundary::<RECORD>(release, run, record);
        run.tasks.lower_shield(shield);
        Self::end_release(ended, released, run)
    }

    /// Give the release function the outcome of the body. Fail if the whole
    /// program has stopped, so that nothing more can run.
    pub(super) fn begin_release(
        bracket: &TaskPair,
        held: Held,
        result: Result<Scalar, Exit>,
        run: &mut Evaluation<'_, '_, '_>,
    ) -> Result<Ended, Exit> {
        let result = match result {
            Err(Exit::Return(value)) => Ok(value),
            other => other,
        };
        let halted = run.provider.as_ref().is_some_and(|host| host.halted());
        if result.is_err() && (halted || run.meter.exceeded()) {
            return Err(result.unwrap_err());
        }
        run.values[bracket.input] = Scalar::Result(match &result {
            Ok(value) => Ok(value.clone().into()),
            Err(exit) => Err(Scalar::Bool(matches!(exit, Exit::Cancelled)).into()),
        });
        Ok(Ended {
            result,
            cancelled_at: run.tasks.cancelled_at.take(),
            first: run.tasks.next_scope,
            _held: Some(held),
        })
    }

    pub(super) fn end_release(
        ended: Ended,
        released: Result<Scalar, Exit>,
        run: &mut Evaluation<'_, '_, '_>,
    ) -> Result<Scalar, Exit> {
        run.tasks.cancelled_at = ended.cancelled_at;
        match (ended.result, released) {
            // The task may have been cancelled during the release, also with
            // the group that it is part of. Say so to the brackets around this
            // one, as the ticket does.
            (Ok(value), Ok(_) | Err(Exit::Return(_))) => {
                run.tasks.cancel_groups();
                run.tasks.check_cancelled().map(|()| value)
            }
            (result, Ok(_) | Err(Exit::Return(_))) => result,
            (Err(Exit::Failure(mut failure)), Err(Exit::Failure(release))) => {
                failure.push_cleanup(release);
                Err(failure.into())
            }
            (_, Err(exit)) => Err(exit),
        }
    }

    /// Run the children of a scope or group until none is left. Return the
    /// failures of dropping cancelled children, and whether the owner was
    /// cancelled meanwhile. A stop does not end this wait, because the owner
    /// may have an item. It does cancel the children of an intake.
    pub(super) fn finish_children<const RECORD: bool>(
        &self,
        id: u64,
        operation: &str,
        step: &Step,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> (Vec<ExecutionFailure>, bool) {
        let mut cleanup = Self::drop_cancelled(id, step, run);
        let mut shield = None;
        let mut cancelled = false;
        let mut stopped = run.tasks.scopes[&id].failed();
        let goes_on = std::mem::replace(&mut run.tasks.actor.goes_on, true);
        while run.tasks.scopes[&id].unfinished() {
            let failure = match self.task_turn::<RECORD>(id, run, record) {
                Ok(true) => None,
                // Only releases are left, and one of them can never go on.
                Ok(false) if stopped && run.tasks.fail_one_wait(id) => None,
                Ok(false) => Some(deadlock(operation)),
                Err(Exit::Failure(failure)) => Some(failure),
                Err(Exit::Cancelled) => {
                    // The owner stops, but not before its children.
                    run.tasks.scopes.get_mut(&id).unwrap().cancel_all();
                    let first = run.tasks.next_scope;
                    shield.get_or_insert_with(|| run.tasks.raise_shield(first));
                    cancelled = true;
                    None
                }
                Err(_) => unreachable!("dispatch only returns a checked failure"),
            };
            if let Some(failure) = failure {
                let scope = run.tasks.scopes.get_mut(&id).unwrap();
                scope.owner_failed(failure);
                // Cancelled children get one chance to release what they hold.
                if std::mem::replace(&mut stopped, true) {
                    scope.abandon();
                } else {
                    scope.cancel_all();
                }
            }
            cleanup.extend(Self::drop_cancelled(id, step, run));
        }
        run.tasks.actor.goes_on = goes_on;
        if let Some(shield) = shield {
            run.tasks.lower_shield(shield);
        }
        (cleanup, cancelled)
    }

    /// Release what dropped children owned, and wake the tasks that waited
    /// for them.
    fn drop_cancelled(
        id: u64,
        step: &Step,
        run: &mut Evaluation<'_, '_, '_>,
    ) -> Vec<ExecutionFailure> {
        let cleanup = Self::drain_cancelled(id, step, run);
        let channels = &run.tasks.channels;
        let scope = run.tasks.scopes.get_mut(&id).unwrap();
        scope.wake(|wait| channels.ready(wait));
        cleanup
    }
}

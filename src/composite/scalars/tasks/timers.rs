//! Waiting for time. A task can be cancelled before it starts and while it
//! waits, never between two waits. Every provider follows the same rule;
//! only the clock and the choice of the next task differ.
use super::super::{Evaluation, Exit, Plan, Scalar, Step, resources};
use super::Tasks;
use crate::modules::{EffectBindings, Instant, ProviderError, SocketDeadline};
use crate::observe::coverage::ScalarEvent;
use crate::simulation::{SleepRequest, Timer};
use crate::{ExecutionFailure, FailureClass};

/// A deadline operation whose scope owner is running children meanwhile.
pub(super) struct TimedWait {
    pub(super) scope: u64,
    /// The child that a timed join cancels at the deadline.
    pub(super) target: Option<usize>,
    pub(super) deadline: Instant,
    /// The same for calls of the target that block.
    pub(super) socket: Option<SocketDeadline>,
    /// The target was cancelled while it waited for children of its own.
    pub(super) expired: bool,
}

/// How a wait with running children ended.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Waited {
    /// Its time has come.
    Due,
    /// A child has run or was cancelled.
    Changed,
    /// The program was asked to stop, and no child has run since. The serve
    /// loops of the children come first, also if the time has come as well.
    Stopped,
}

impl Tasks {
    /// The earliest timed join that will cancel the current task or a task
    /// that waits for it, if the current wait ends after its deadline. The
    /// wait ends at `until`, or at an unknown time. Outer joins come first
    /// when deadlines are equal.
    fn enclosing_join(
        &self,
        until: Option<&Instant>,
    ) -> Result<Option<(usize, Instant)>, ExecutionFailure> {
        if self.timed.is_empty() {
            return Ok(None);
        }
        // A target on the call stack need not be an ancestor: a task that
        // yields in a file callback runs its siblings on top of itself.
        let ancestors: Vec<_> = self.cancelling_ancestors().collect();
        let mut earliest: Option<(usize, &Instant)> = None;
        for (index, wait) in self.timed.iter().enumerate() {
            if wait
                .target
                .is_some_and(|slot| ancestors.contains(&(wait.scope, slot)))
                && match until {
                    Some(until) => !wait.deadline.reached(until)?,
                    None => true,
                }
                && match earliest {
                    Some((_, deadline)) => !wait.deadline.reached(deadline)?,
                    None => true,
                }
            {
                earliest = Some((index, &wait.deadline));
            }
        }
        Ok(earliest.map(|(index, deadline)| (index, deadline.clone())))
    }

    fn expire_join(&mut self, index: usize) -> Exit {
        let wait = &mut self.timed[index];
        wait.expired = true;
        let slot = wait.target.expect("a timed join");
        self.scopes
            .get_mut(&wait.scope)
            .unwrap()
            .request_cancel(slot);
        Exit::Cancelled
    }

    fn waits_for_timer(&self, scopes: &[u64]) -> bool {
        scopes
            .iter()
            .any(|scope| self.scopes[scope].sleeping() || self.group_timer_pending(*scope))
    }

    fn has_runnable(&self, scopes: &[u64]) -> bool {
        scopes.iter().any(|scope| self.scopes[scope].has_runnable())
    }
}

fn clock_error(error: ProviderError) -> Exit {
    match error {
        ProviderError::Abort(failure) => failure,
        ProviderError::Modeled(error) => ExecutionFailure::new(
            FailureClass::HostOperation,
            "task.schedule",
            format!("task clock: {error}"),
        ),
    }
    .into()
}

impl Plan {
    /// Wait in the scope `id`. If its owner is releasing something, then a
    /// cancellation from outside does not end the wait. It does reach the
    /// children that are older than the release, even while they are parked.
    /// Return whether it did, because a join may then have its answer. If the
    /// owner runs an intake in the release, a stop still ends that.
    fn wait_in(
        &self,
        id: u64,
        run: &mut Evaluation<'_, '_, '_>,
        wait: impl FnOnce(&mut Evaluation<'_, '_, '_>) -> Result<(), Exit>,
    ) -> Result<bool, Exit> {
        if !run.tasks.has_older_children(id) {
            return wait(run).map(|()| false);
        }
        let shield = run.tasks.actor.shield.take();
        let goes_on = run.tasks.actor.goes_on;
        run.tasks.actor.goes_on |= run.tasks.actor.intake.is_none();
        let result = wait(run);
        let cancelled = run.tasks.running_cancelled();
        run.tasks.actor.goes_on = goes_on;
        run.tasks.actor.shield = shield;
        if !matches!(result, Err(Exit::Cancelled)) || !cancelled {
            return result.map(|()| false);
        }
        let scope = run.tasks.scopes.get_mut(&id).unwrap();
        scope.cancel_older();
        let timers = scope.take_cancelled_timers();
        if let Some(provider) = run.provider.as_deref_mut() {
            for timer in timers {
                provider.cancel_task_timer(timer);
            }
        }
        self.settle_cancelled(run);
        run.tasks.check_running_cancelled().map(|()| true)
    }

    /// Make the children of `id` runnable whose timers are due. With
    /// `advance` and nothing to run, wait for the next timer up to `until`.
    /// See `wait_in` for the result.
    pub(super) fn admit_timers(
        &self,
        id: u64,
        advance: bool,
        until: Option<&Instant>,
        run: &mut Evaluation<'_, '_, '_>,
    ) -> Result<bool, Exit> {
        self.wait_in(id, run, |run| Self::admit_due(id, advance, until, run))
    }

    fn admit_due(
        id: u64,
        advance: bool,
        until: Option<&Instant>,
        run: &mut Evaluation<'_, '_, '_>,
    ) -> Result<(), Exit> {
        run.tasks.notice_stop(run.provider.as_deref_mut())?;
        let join = run.tasks.enclosing_join(until)?;
        if let (Some((index, deadline)), Some(provider)) = (&join, run.provider.as_deref_mut())
            && provider
                .task_deadline_passed(deadline)
                .map_err(clock_error)?
        {
            return Err(run.tasks.expire_join(*index));
        }
        Self::wake_due(false, until, &join, run)?;
        if !advance {
            return Ok(());
        }
        loop {
            let scopes = run.tasks.dispatch_scopes(id);
            if !run.tasks.waits_for_timer(&scopes)
                || run.tasks.has_runnable(&scopes)
                || !Self::wake_due(true, until, &join, run)?
            {
                return Ok(());
            }
        }
    }

    /// Return whether a timer was due, or the wait has to begin again. If
    /// `join` ends before the next timer, it cancels its target here.
    fn wake_due(
        advance: bool,
        until: Option<&Instant>,
        join: &Option<(usize, Instant)>,
        run: &mut Evaluation<'_, '_, '_>,
    ) -> Result<bool, Exit> {
        let Some(provider) = run.provider.as_deref_mut() else {
            return Ok(false);
        };
        run.tasks.begin_wait(Some(provider), true)?;
        let requested = run.tasks.stop_requested.is_some();
        let waited = Self::wait_for_timers(advance, until, join, provider);
        // A stop comes before a timer at the same moment, but only in an intake.
        run.tasks.see_stop(Some(provider));
        // The provider has forgotten these timers, so wake their tasks even if
        // the program stops now. They may be releasing something.
        if let Ok((timers, _)) = &waited {
            run.tasks.wake_timers(timers);
        }
        // A stop comes before the end of a join, also at the same moment.
        run.tasks.notice_stop(Some(provider))?;
        if advance && !requested && run.tasks.stop_requested.is_some() {
            // The wait may have ended early for the serve loops of other
            // tasks, so nothing else follows from its end.
            return Ok(true);
        }
        let (timers, ended) = waited?;
        if let Some(index) = ended {
            return Err(run.tasks.expire_join(index));
        }
        Ok(!timers.is_empty())
    }

    /// Return the timers that are due, and the timed join that has ended.
    fn wait_for_timers(
        advance: bool,
        until: Option<&Instant>,
        join: &Option<(usize, Instant)>,
        provider: &mut EffectBindings<'_>,
    ) -> Result<(Vec<Timer>, Option<usize>), Exit> {
        let join = join.as_ref();
        let ceiling = join.map(|(_, deadline)| deadline).or(until);
        let timers = provider
            .admit_task_timers(advance, ceiling)
            .map_err(clock_error)?;
        if advance
            && timers.is_empty()
            && let Some((index, deadline)) = join
        {
            let due = provider.wait_task_clock(deadline).map_err(clock_error)?;
            return Ok((due, Some(*index)));
        }
        Ok((timers, None))
    }

    /// Park a child until its timer is due. A scope owner stays on the stack
    /// and runs its children until then.
    pub(in crate::composite::scalars) fn task_sleep<const RECORD: bool>(
        &self,
        request: SleepRequest,
        step: &Step,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        let owned = run.tasks.actor.owned_scope;
        if owned.is_none() && run.task_checkpoint.is_none() {
            return Err(ExecutionFailure::unsupported_target(
                step.op.name(),
                "simulation",
                "blocking child sleep requires a resumable region",
            )
            .into());
        }
        let timer = run
            .provider
            .as_deref_mut()
            .unwrap()
            .schedule_task_timer(request)
            .map_err(|error| resources::cleanup_failure(step, step.op.name(), error))?;
        let Some(scope) = owned else {
            return Err(Exit::Sleeping(timer));
        };
        let waited = self.drive_until::<RECORD>(scope, timer, false, run, record);
        // The clock can fail in this wait.
        waited.map_err(|exit| match exit {
            Exit::Failure(failure) => resources::at(step, step.op.name(), failure).into(),
            exit => exit,
        })?;
        Ok(Scalar::Unit)
    }

    /// Run the children of `scope` until `deadline`, or until something else
    /// happens that the caller may wait for.
    pub(super) fn wait_for_deadline<const RECORD: bool>(
        &self,
        scope: u64,
        deadline: &Instant,
        step: &Step,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Waited, Exit> {
        let provider = run.provider.as_deref_mut().expect("clock bindings");
        let timer = provider
            .schedule_task_timer(SleepRequest::Until(deadline.clone()))
            .map_err(|error| resources::cleanup_failure(step, step.op.name(), error))?;
        self.drive_until::<RECORD>(scope, timer, true, run, record)
    }

    /// Run the children of `scope` until `timer` is due. With `early`, return
    /// after the first change to any of them.
    pub(super) fn drive_until<const RECORD: bool>(
        &self,
        scope: u64,
        timer: Timer,
        early: bool,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Waited, Exit> {
        let requested = run.tasks.stop_requested.is_some();
        let until = run.provider.as_ref().unwrap().task_timer_deadline(timer);
        let until = until.as_ref();
        let result = (|| {
            loop {
                // A child can work past the end of this wait.
                let mut changed = self.admit_timers(scope, false, until, run)?;
                if !changed {
                    if early && !requested && run.tasks.stop_requested.is_some() {
                        return Ok(Waited::Stopped);
                    }
                    if !run.provider.as_ref().unwrap().task_timer_pending(timer) {
                        return Ok(Waited::Due);
                    }
                    changed = self.dispatch_task::<RECORD>(scope, false, until, run, record)?;
                    if changed {
                        run.tasks.check_cancelled()?;
                    } else {
                        changed = self.wait_in(scope, run, |run| {
                            let join = run.tasks.enclosing_join(until)?;
                            Self::wake_due(true, until, &join, run).map(|_| ())
                        })?;
                    }
                }
                if changed && early {
                    return Ok(Waited::Changed);
                }
            }
        })();
        if !matches!(result, Ok(Waited::Due)) {
            run.provider
                .as_deref_mut()
                .unwrap()
                .cancel_task_timer(timer);
        }
        result
    }
}

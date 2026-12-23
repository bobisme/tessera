//! Waiting for time. A task can be cancelled before it starts and while it
//! waits, never between two waits. Every provider follows the same rule;
//! only the clock and the choice of the next task differ.
use super::super::{Evaluation, Exit, Plan, Scalar, Step, resources};
use super::Tasks;
use crate::modules::{Instant, ProviderError};
use crate::observe::coverage::ScalarEvent;
use crate::simulation::SleepRequest;
use crate::{ExecutionFailure, FailureClass};

/// A deadline operation whose scope owner is running children meanwhile.
pub(super) struct TimedWait {
    pub(super) scope: u64,
    /// The child that a timed join cancels at the deadline.
    pub(super) target: Option<usize>,
    pub(super) deadline: Instant,
    /// The target was cancelled while it waited for children of its own.
    pub(super) expired: bool,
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
        let mut ancestors = Vec::new();
        let mut actor = self.actor.running;
        while let Some(task) = actor {
            ancestors.push(task);
            actor = self.scope_parents.get(&task.0).copied();
        }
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
    /// Make the children of `id` runnable whose timers are due. With
    /// `advance` and nothing to run, wait for the next timer up to `until`.
    pub(super) fn admit_timers(
        id: u64,
        advance: bool,
        until: Option<&Instant>,
        run: &mut Evaluation<'_, '_, '_>,
    ) -> Result<(), Exit> {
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

    /// Return whether a timer was due. If `join` ends before the next timer,
    /// it cancels its target here.
    fn wake_due(
        advance: bool,
        until: Option<&Instant>,
        join: &Option<(usize, Instant)>,
        run: &mut Evaluation<'_, '_, '_>,
    ) -> Result<bool, Exit> {
        let Some(provider) = run.provider.as_deref_mut() else {
            return Ok(false);
        };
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
            run.tasks.wake_timers(&due);
            return Err(run.tasks.expire_join(*index));
        }
        run.tasks.wake_timers(&timers);
        run.tasks.check_running_cancelled()?;
        Ok(!timers.is_empty())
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
        let until = run.provider.as_ref().unwrap().task_timer_deadline(timer);
        let until = until.as_ref();
        let result = (|| {
            loop {
                // A child can work past the end of this wait.
                Self::admit_timers(scope, false, until, run)?;
                if !run.provider.as_ref().unwrap().task_timer_pending(timer) {
                    return Ok(Scalar::Unit);
                }
                if self.dispatch_task::<RECORD>(scope, false, until, run, record)? {
                    run.tasks.check_cancelled()?;
                } else {
                    let join = run.tasks.enclosing_join(until)?;
                    Self::wake_due(true, until, &join, run)?;
                }
            }
        })();
        if result.is_err() {
            run.provider
                .as_deref_mut()
                .unwrap()
                .cancel_task_timer(timer);
        }
        result
    }
}

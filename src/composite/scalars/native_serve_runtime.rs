//! `std.task.serve` for generated Rust futures. The rules are those of the
//! interpreter; see `tasks/serve.rs`.
use super::*;
use crate::modules::{
    stop,
    stop_request::{Held, Interrupt, Stop, StopReason},
};

impl Scheduler<'_> {
    /// The task `first` and the tasks that opened the scopes around it.
    fn owners(&self, first: Option<Ticket>) -> impl Iterator<Item = Ticket> + '_ {
        std::iter::successors(first, |Ticket(scope, _)| self.parents.get(scope).copied())
    }

    /// Whether the task is part of a running intake.
    fn started_in_intake(&self, task: Option<Ticket>) -> bool {
        !self.intakes.is_empty()
            && (self.owners(task))
                .find_map(|Ticket(scope, slot)| self.scopes[&scope].in_intake(slot))
                .unwrap_or(false)
    }

    /// Whether a stop cancelled the task, or one that owns it.
    pub(super) fn is_stopped(&self, task: Option<Ticket>) -> bool {
        self.stop_requested.is_some()
            && (self.owners(task)).any(|Ticket(scope, slot)| self.scopes[&scope].stopped(slot))
    }

    /// Whether the current operation is part of an intake. A release function
    /// is not part of the intakes around it.
    fn in_intake(&self) -> bool {
        self.actor.intake.is_some()
            || self.actor.shield.is_none() && self.started_in_intake(self.actor.running)
    }

    /// Forget an intake that has ended. If a stop ended it, cancel the tasks
    /// that it started.
    fn end_children(&mut self, id: u64, stopped: bool) {
        let outer = self.actor.intake;
        for scope in self.scopes.values_mut() {
            scope.leave_intake(id, outer, stopped);
            for timer in scope.take_cancelled_timers() {
                self.timers.remove(&timer);
            }
        }
    }

    /// Whether a request to stop has ended the intake that the task runs.
    pub(super) fn intake_ended(&self) -> bool {
        self.actor.intake.is_some_and(|id| self.intakes[&id])
    }

    /// Look for a request to stop the program. Call this only where a task can
    /// be cancelled.
    fn see_stop(&mut self) {
        match stop::interrupt_waits(Interrupt::Never) {
            Stop::Running => {}
            Stop::Requested(reason) => {
                self.stop_requested.get_or_insert(reason);
            }
            Stop::Cancelled(reason) => {
                self.stop_requested.get_or_insert(reason);
                self.stopped = true;
            }
        }
        if self.stop_requested.is_none() || self.intakes.is_empty() {
            return;
        }
        let owner = |id| self.parents.get(id).copied();
        let owners: Vec<_> = (self.scopes.keys())
            .map(|id| self.started_in_intake(owner(id)))
            .collect();
        for (scope, owner) in self.scopes.values_mut().zip(owners) {
            scope.end_intakes(&mut self.intakes, owner);
            for timer in scope.take_cancelled_timers() {
                self.timers.remove(&timer);
            }
        }
    }

    /// If the program was asked to stop, end the current intake, or cancel the
    /// current task if an intake started it. That does not end the intake,
    /// which may have its item already. Call this where a wait begins, or has
    /// ended without a result.
    pub(super) fn end_intake(&mut self) {
        if self.stop_requested.is_none() || self.actor.goes_on {
            return;
        }
        if let Some(id) = self.actor.intake {
            self.intakes.insert(id, true);
        } else if self.in_intake() {
            let Ticket(scope, slot) = self.actor.running.expect("a task of an intake");
            self.scopes.get_mut(&scope).unwrap().stop(slot);
        }
    }

    /// The end of a yield, which is a wait without a result. The program may
    /// have been asked to stop meanwhile.
    pub(super) fn end_yield(&mut self) {
        if self.in_intake() {
            self.see_stop();
            self.end_intake();
        }
    }

    /// The child of `ticket` was cancelled. If a stop did that, the wait for
    /// it has no result.
    pub(super) fn end_join(&mut self, Ticket(scope, slot): Ticket) -> Result<()> {
        self.end_empty_wait(self.scopes[&scope].stopped(slot))
    }

    /// A wait has found that nothing will come. If that is because of a stop,
    /// the intake must not take it for a result.
    pub(super) fn end_empty_wait(&mut self, by_stop: bool) -> Result<()> {
        if by_stop {
            self.end_intake();
            self.check_running()?;
        }
        Ok(())
    }

    pub(super) fn check_running(&self) -> Result<()> {
        if self.intake_ended() || self.running_cancelled() {
            return Err(task_cancelled());
        }
        Ok(())
    }
}

impl<'a, 'p: 'a> Context<'a, 'p> {
    /// Cancel the current operation if a request to stop the program does
    /// that. Call this only where a task can be cancelled, never between two
    /// waits.
    pub(super) fn notice_stop(&self) -> Result<()> {
        let runtime = self.runtime();
        let mut state = runtime.scheduler.borrow_mut();
        state.see_stop();
        state.end_intake();
        state.check_running()
    }

    /// Run a wait that a request to stop the program can end. `shared` says
    /// that other tasks wait at the same time. If the wait is `complete`, the
    /// intake of a serve loop goes on, so that its result is not lost.
    pub(super) fn interruptible<T>(
        &self,
        shared: bool,
        wait: impl FnOnce() -> T,
        complete: impl FnOnce(&T) -> bool,
    ) -> Result<T> {
        self.notice_stop()?;
        let runtime = self.runtime();
        {
            let state = runtime.scheduler.borrow();
            let ends_intake = shared || state.in_intake();
            stop::interrupt_waits(if state.stop_requested.is_none() && ends_intake {
                Interrupt::Requested
            } else if state.interruptible() {
                Interrupt::Cancelled
            } else {
                Interrupt::Never
            });
        }
        let result = wait();
        let mut state = runtime.scheduler.borrow_mut();
        state.see_stop();
        if !complete(&result) {
            state.end_intake();
        }
        state.check_running()?;
        Ok(result)
    }

    pub(super) fn stop_requested(&self) -> bool {
        self.runtime().scheduler.borrow().stop_requested.is_some()
    }

    /// `std.task.requestStop`. From now on, the first signal does not cancel
    /// the program, because it is already finishing.
    pub(in crate::scalar) fn request_stop(&self) -> Scalar {
        let runtime = self.runtime();
        let mut state = runtime.scheduler.borrow_mut();
        state.stop_requested.get_or_insert(StopReason::Requested);
        state.finishing.get_or_insert_with(stop::serve);
        Scalar::Unit
    }

    /// A signal does not end the process while a serve loop runs.
    pub(in crate::scalar) fn serve(&self) -> Held {
        stop::serve()
    }

    /// Run the `next` function of a serve loop. Return `None` if a request to
    /// stop the program came before or cancelled it. That also ends an intake
    /// around this loop.
    pub(in crate::scalar) async fn intake(
        &self,
        body: impl Future<Output = Result<Scalar>>,
    ) -> Result<Option<Scalar>> {
        let runtime = self.runtime();
        let id = {
            self.notice_stop()?;
            let mut state = runtime.scheduler.borrow_mut();
            if state.stop_requested.is_some() {
                return Ok(None);
            }
            let id = state.next_intake;
            state.next_intake += 1;
            state.intakes.insert(id, false);
            id
        };
        let mut body = pin!(body);
        let result = poll_fn(|context| {
            let outer = runtime.scheduler.borrow_mut().actor.intake.replace(id);
            let polled = body.as_mut().poll(context);
            let actor = &mut runtime.scheduler.borrow_mut().actor;
            actor.intake = outer;
            if polled.is_pending() {
                actor.on_stop.get_or_insert(OnStop::EndIntake(id));
            }
            polled
        })
        .await;
        let mut state = runtime.scheduler.borrow_mut();
        let ended = state.intakes.remove(&id).expect("a running intake");
        let stopped = ended && result.as_ref().is_err_and(is_cancelled);
        state.end_children(id, stopped);
        if stopped {
            state.end_intake();
        }
        match result {
            // The task itself can have been cancelled as well.
            Err(_) if stopped && !state.cancelled() => Ok(None),
            result => result.map(Some),
        }
    }

    pub(in crate::scalar) async fn work(
        &self,
        body: impl Future<Output = Result<Scalar>>,
    ) -> Result<()> {
        body.await.map(|_| ())
    }

    /// Why a serve loop ended; see `stopReason` in `std.task`.
    pub(in crate::scalar) fn stop_reason(&self) -> Scalar {
        let runtime = self.runtime();
        let reason = runtime.scheduler.borrow().stop_requested;
        Scalar::Int(reason.expect("a request to stop") as i64)
    }
}

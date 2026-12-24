//! `std.task.serve`. An intake is one run of its `next` function. A request
//! to stop the program cancels every intake that waits, or that begins to,
//! and nothing else. The loop catches that, and returns the reason.
use super::super::{Evaluation, Exit, Kind, Plan, Scalar, ScalarOp, Step, TaskPair};
use super::{Tasks, Ticket, frames::step_reads};
use crate::modules::{ChannelOp, EffectBindings, Interrupt, Stop, StopReason, stop};
use crate::observe::coverage::ScalarEvent;

impl TaskPair {
    pub(in crate::composite::scalars) fn kind(&self, slots: &[Kind]) -> Result<Kind, String> {
        let [first, second] = self.blocks.each_ref().map(|block| &slots[block.result]);
        let name = self.op.pair_name();
        let serves = self.op.serves();
        if *second != Kind::Unit {
            let role = if serves { "work" } else { "release" };
            return Err(format!(
                "the {role} function of {name} must return Unit, got {second}"
            ));
        }
        Ok(if serves { Kind::INT } else { first.clone() })
    }

    /// Refuse a serve loop over a channel. It would lose messages when the
    /// program stops, and never end when the channel is closed.
    pub(in crate::composite::scalars) fn check_intake(
        &self,
        previous: &[Step],
        slots: &[Kind],
    ) -> Result<(), String> {
        let next = &self.blocks[0].steps;
        if !self.op.serves() {
            return Ok(());
        }
        let steps = &previous[next.clone()];
        let receive = steps.iter().find_map(|step| match step.op {
            ScalarOp::Channel(
                op @ (ChannelOp::Receive | ChannelOp::ReceiveUntil | ChannelOp::DrainUntil),
                _,
            ) => Some(op),
            _ => None,
        });
        // Taking only the sender of a channel is allowed.
        let takes_receiver = |(index, step): (usize, &Step)| {
            let other_field = matches!(step.op, ScalarOp::Field(_))
                && !slots[next.start + index + 1].contains_receiver();
            !other_field
                && step_reads(step)
                    .any(|slot| slot <= next.start && slots[slot].contains_receiver())
        };
        match receive {
            Some(op) if steps.iter().enumerate().any(takes_receiver) => Err(format!(
                "the next function of serve cannot {} from a channel that it did not open: \
                 messages would be lost when the program stops, and the loop would not end when \
                 the channel is closed",
                op.name()
            )),
            _ => Ok(()),
        }
    }
}

/// A running intake, and the one that it is part of.
pub(super) struct Intake {
    id: u64,
    outer: Option<u64>,
}

impl Tasks {
    /// The task `first` and the tasks that opened the scopes around it.
    fn owners(&self, first: Option<(u64, usize)>) -> impl Iterator<Item = (u64, usize)> + '_ {
        std::iter::successors(first, |(scope, _)| self.scope_parents.get(scope).copied())
    }

    /// Whether the task is part of a running intake.
    fn started_in_intake(&self, task: Option<(u64, usize)>) -> bool {
        !self.intakes.is_empty()
            && (self.owners(task))
                .find_map(|(scope, slot)| self.scopes[&scope].in_intake(slot))
                .unwrap_or(false)
    }

    /// Whether a stop cancelled the task, or one that owns it.
    pub(super) fn is_stopped(&self, task: Option<(u64, usize)>) -> bool {
        self.stop_requested.is_some()
            && (self.owners(task)).any(|(scope, slot)| self.scopes[&scope].stopped(slot))
    }

    /// Whether the current operation is part of an intake. A release function
    /// is not part of the intakes around it.
    pub(super) fn in_intake(&self) -> bool {
        self.actor.intake.is_some()
            || self.actor.shield.is_none() && self.started_in_intake(self.actor.running)
    }

    /// Whether a request to stop has ended the intake that the task runs.
    pub(super) fn intake_ended(&self) -> bool {
        self.actor.intake.is_some_and(|id| self.intakes[&id])
    }

    /// Look for a request to stop the program. Call this only where a task can
    /// be cancelled.
    pub(super) fn see_stop(&mut self, mut provider: Option<&mut EffectBindings<'_>>) {
        let stop = provider.as_deref_mut().map_or(Stop::Running, |provider| {
            provider.interrupt_waits(Interrupt::Never)
        });
        match stop {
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
        let owner = |id| self.scope_parents.get(id).copied();
        let owners: Vec<_> = (self.scopes.keys())
            .map(|id| self.started_in_intake(owner(id)))
            .collect();
        for (scope, owner) in self.scopes.values_mut().zip(owners) {
            scope.end_intakes(&mut self.intakes, owner);
            for timer in scope.take_cancelled_timers() {
                if let Some(provider) = provider.as_deref_mut() {
                    provider.cancel_task_timer(timer);
                }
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
            let (scope, slot) = self.actor.running.expect("a task of an intake");
            self.scopes.get_mut(&scope).unwrap().stop(slot);
        }
    }

    /// The end of a yield, which is a wait without a result. The program may
    /// have been asked to stop meanwhile.
    pub(super) fn end_yield(&mut self, provider: Option<&mut EffectBindings<'_>>) {
        if self.in_intake() {
            self.see_stop(provider);
            self.end_intake();
        }
    }

    /// The child of `ticket` was cancelled. If a stop did that, the wait for
    /// it has no result.
    pub(super) fn end_join(&mut self, Ticket(scope, slot): Ticket) -> Result<(), Exit> {
        self.end_empty_wait(self.scopes[&scope].stopped(slot))
    }

    /// A wait has found that nothing will come. If that is because of a stop,
    /// the intake must not take it for a result.
    pub(super) fn end_empty_wait(&mut self, by_stop: bool) -> Result<(), Exit> {
        if by_stop {
            self.end_intake();
            self.check_running_cancelled()?;
        }
        Ok(())
    }

    /// `std.task.requestStop`. From now on, the first signal does not cancel
    /// the program, because it is already finishing.
    pub(super) fn request_stop(&mut self) {
        self.stop_requested.get_or_insert(StopReason::Requested);
        self.finishing.get_or_insert_with(stop::serve);
    }

    /// Continue an intake that was parked, or begin it.
    pub(super) fn enter_intake(&mut self, id: u64) -> Intake {
        Intake {
            id,
            outer: self.actor.intake.replace(id),
        }
    }

    /// Forget an intake that has ended. If a stop ended it, cancel the tasks
    /// that it started.
    fn end_children(
        &mut self,
        id: u64,
        stopped: bool,
        mut provider: Option<&mut EffectBindings<'_>>,
    ) {
        let outer = self.actor.intake;
        for scope in self.scopes.values_mut() {
            scope.leave_intake(id, outer, stopped);
            for timer in scope.take_cancelled_timers() {
                if let Some(provider) = provider.as_deref_mut() {
                    provider.cancel_task_timer(timer);
                }
            }
        }
    }

    pub(super) fn leave_intake(&mut self, intake: Intake) {
        debug_assert_eq!(self.actor.intake, Some(intake.id));
        self.actor.intake = intake.outer;
    }
}

impl Plan {
    /// Begin an intake, or return `None` if the program was asked to stop.
    pub(super) fn begin_intake(
        step: &Step,
        run: &mut Evaluation<'_, '_, '_>,
    ) -> Result<Option<u64>, Exit> {
        run.enter_iteration(step)?;
        run.tasks.notice_stop(run.provider.as_deref_mut())?;
        if run.tasks.stop_requested.is_some() {
            return Ok(None);
        }
        let id = run.tasks.next_intake;
        run.tasks.next_intake += 1;
        run.tasks.intakes.insert(id, false);
        Ok(Some(id))
    }

    /// The item that an intake returned, or `None` if a request to stop the
    /// program cancelled it.
    pub(super) fn finish_intake(
        id: u64,
        result: Result<Scalar, Exit>,
        run: &mut Evaluation<'_, '_, '_>,
    ) -> Result<Option<Scalar>, Exit> {
        let ended = run.tasks.intakes.remove(&id).expect("a running intake");
        let stopped = ended && matches!(result, Err(Exit::Cancelled));
        run.tasks
            .end_children(id, stopped, run.provider.as_deref_mut());
        match result {
            Err(Exit::Cancelled) if stopped => {
                // The stop also ends an intake around this loop. The task
                // itself can have been cancelled as well.
                run.tasks.end_intake();
                run.tasks.check_cancelled()?;
                run.tasks.cancelled_at = None;
                Ok(None)
            }
            Err(Exit::Return(value)) => Ok(Some(value)),
            other => other.map(Some),
        }
    }

    /// Why a serve loop ended; see `stopReason` in `std.task`.
    pub(super) fn stop_reason(run: &Evaluation<'_, '_, '_>) -> Scalar {
        let reason = run.tasks.stop_requested.expect("a request to stop");
        Scalar::Int(reason as i64)
    }

    pub(in crate::composite::scalars) fn eval_pair<const RECORD: bool>(
        &self,
        pair: &TaskPair,
        step: &Step,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        if !pair.op.serves() {
            return self.eval_bracket::<RECORD>(pair, run, record);
        }
        let _serving = stop::serve();
        let [next, work] = &pair.blocks;
        while let Some(id) = Self::begin_intake(step, run)? {
            let intake = run.tasks.enter_intake(id);
            let result = self.eval_boundary::<RECORD>(next, run, record);
            run.tasks.leave_intake(intake);
            let Some(item) = Self::finish_intake(id, result, run)? else {
                break;
            };
            run.values[pair.input] = item;
            self.eval_boundary::<RECORD>(work, run, record)?;
        }
        Ok(Self::stop_reason(run))
    }
}

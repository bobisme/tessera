use super::super::{Evaluation, Exit, Kind, Plan, Scalar, Step, resources};
use super::timers::{TimedWait, Waited};
use crate::modules::{ChannelOp, EffectBindings, Instant, ProviderError, SocketDeadline};
use crate::observe::coverage::ScalarEvent;
use crate::task::Ticket;
use crate::{ExecutionFailure, FailureClass};
use std::{cmp::Ordering, time};

impl ChannelOp {
    pub(super) fn deadline_kind(self, input: &Kind, deadline: &Kind) -> Result<Kind, String> {
        if *deadline != Kind::Instant {
            return Err(format!("{} requires a monotonic Instant", self.name()));
        }
        let value = match (self, input) {
            (Self::JoinUntil, Kind::Task(value)) | (Self::ReceiveUntil, Kind::Receiver(value)) => {
                Kind::Option(value.clone())
            }
            (Self::DrainUntil, Kind::Receiver(value)) if !value.contains_task() => {
                Kind::seq(value.as_ref().clone())
            }
            _ => return Err(format!("{} cannot wait on {input}", self.name())),
        };
        Ok(Kind::Record(
            [
                ("value".into(), value),
                ("timedOut".into(), Kind::Bool),
                ("tied".into(), Kind::Bool),
            ]
            .into(),
        ))
    }
}

fn outcome(value: Scalar, timed_out: bool, tied: bool) -> Scalar {
    Scalar::Record(
        [
            ("value".into(), value),
            ("timedOut".into(), Scalar::Bool(timed_out)),
            ("tied".into(), Scalar::Bool(tied)),
        ]
        .into(),
    )
}

fn timer_error(step: &Step, error: ProviderError) -> Exit {
    resources::cleanup_failure(step, step.op.name(), error).into()
}

pub(super) fn sample(
    provider: &mut EffectBindings<'_>,
    step: &Step,
    deadline: &Instant,
) -> Result<(Ordering, Option<SocketDeadline>), Exit> {
    provider
        .require_task_timer()
        .map_err(|error| timer_error(step, error))?;
    let host_sample = (!provider.schedules_tasks()).then(time::Instant::now);
    let now = provider
        .monotonic_now()
        .map_err(|error| timer_error(step, error))?;
    provider.observe_deadline(deadline);
    let reached = now
        .reached(deadline)
        .map_err(|error| resources::at(step, step.op.name(), error))?;
    let ordering = if !reached {
        Ordering::Less
    } else if now == *deadline {
        Ordering::Equal
    } else {
        Ordering::Greater
    };
    let io_deadline = host_sample
        .map(|sample| SocketDeadline::new(deadline.clone(), &now, sample))
        .transpose()
        .map_err(|error| resources::at(step, step.op.name(), error))?;
    Ok((ordering, io_deadline))
}

impl Plan {
    pub(super) fn eval_deadline<const RECORD: bool>(
        &self,
        index: usize,
        op: ChannelOp,
        deadline: usize,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        let step = &self.steps[index];
        let scope = run.tasks.owned(op.name())?;
        let Scalar::Instant(deadline) = run.values[deadline].clone() else {
            unreachable!("checked deadline")
        };
        let (ticket, channel) = match run.values[step.src] {
            Scalar::Task(id, slot) => (Some(Ticket(id, slot)), None),
            Scalar::Receiver(id) => {
                let Some(channel) = run.tasks.channels.open.get(&id) else {
                    return Err(invalid_receiver(op));
                };
                if channel.scope != scope || channel.receiver.is_some() {
                    return Err(invalid_receiver(op));
                }
                (None, Some(id))
            }
            _ => unreachable!("checked deadline operation"),
        };
        let provider = run.provider.as_deref_mut().expect("clock bindings");
        let (mut time, mut io_deadline) = sample(provider, step, &deadline)?;
        if matches!(op, ChannelOp::DrainUntil) {
            let id = channel.unwrap();
            self.channel_operation::<RECORD>(index, ChannelOp::CloseSend, None, run, record)?;
            let mut values = vec![];
            while time.is_lt() && run.tasks.channels.open[&id].fifo.pending() {
                let Scalar::Option(Some(value)) =
                    self.channel_operation::<RECORD>(index, ChannelOp::Receive, None, run, record)?
                else {
                    unreachable!("buffered message");
                };
                values.push(value.as_ref().clone());
                (time, _) = sample(run.provider.as_deref_mut().unwrap(), step, &deadline)?;
            }
            let timed_out = run.tasks.channels.open[&id].fifo.pending();
            self.channel_operation::<RECORD>(index, ChannelOp::CloseReceive, None, run, record)?;
            return Ok(outcome(
                Scalar::Seq(values.into()),
                timed_out,
                timed_out && time.is_eq(),
            ));
        }
        let mut expired = false;
        loop {
            let ready = if let Some(ticket) = ticket {
                run.tasks
                    .scopes
                    .get_mut(&scope)
                    .unwrap()
                    .join_ready(&run.tasks.actor.path, ticket)?
            } else {
                run.tasks.channels.open[&channel.unwrap()]
                    .fifo
                    .receive_ready()
            };
            if ready || !time.is_lt() {
                let winner = ready && !expired && !time.is_gt();
                let value = if let Some(ticket) = ticket {
                    // An expired child looks finished, but was not dropped.
                    let stopped = if ready && !expired {
                        Ok(())
                    } else {
                        Self::cancel_task(scope, ticket, step, run)
                    };
                    let value = run
                        .tasks
                        .scopes
                        .get_mut(&scope)
                        .unwrap()
                        .settle(&run.tasks.actor.path, ticket)?;
                    stopped?;
                    if value.is_none() && !expired {
                        run.tasks.end_join(ticket)?;
                    }
                    Scalar::Option(value.filter(|_| winner).map(Into::into))
                } else if winner {
                    self.channel_operation::<RECORD>(index, ChannelOp::Receive, None, run, record)?
                } else {
                    Scalar::Option(None)
                };
                return Ok(outcome(value, !winner, winner && time.is_eq()));
            }
            if let (Some(inner), Some(outer)) = (&mut io_deadline, &run.tasks.network_deadline) {
                inner
                    .intersect(outer)
                    .map_err(|error| resources::at(step, op.name(), error))?;
            }
            run.tasks.timed.push(TimedWait {
                scope,
                target: ticket.map(|ticket| ticket.1),
                deadline: deadline.clone(),
                expired: false,
            });
            let previous = std::mem::replace(&mut run.tasks.network_deadline, io_deadline);
            let ran = self.dispatch_task::<RECORD>(scope, true, Some(&deadline), run, record);
            run.tasks.network_deadline = previous;
            expired |= run.tasks.timed.pop().expect("this wait").expired;
            let ran = ran?;
            run.tasks.check_cancelled()?;
            let waited = if ran {
                Waited::Changed
            } else {
                self.wait_for_deadline::<RECORD>(scope, &deadline, step, run, record)?
            };
            let now;
            (now, io_deadline) = sample(run.provider.as_deref_mut().unwrap(), step, &deadline)?;
            if waited == Waited::Stopped {
                continue;
            }
            time = now;
            if waited == Waited::Due && time.is_lt() {
                return Err(ExecutionFailure::new(
                    FailureClass::HostAbort,
                    op.name(),
                    "timer returned before the deadline",
                )
                .into());
            }
        }
    }
}

fn invalid_receiver(op: ChannelOp) -> Exit {
    ExecutionFailure::new(
        FailureClass::Precondition,
        op.name(),
        "deadline operation requires the scope's own receiver",
    )
    .into()
}

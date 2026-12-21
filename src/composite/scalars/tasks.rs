use super::{Block, Evaluation, Exit, Kind, Plan, Scalar, ScalarOp, Step, resources};
use crate::modules::{Capability, Instant, SocketDeadline, SocketOwner, TaskOp};
use crate::observe::coverage::ScalarEvent;
use crate::simulation::{SleepRequest, Timer};
use crate::task::{Path, Scope, Ticket};
use crate::{ExecutionFailure, FailureClass};
use std::collections::{BTreeMap, BTreeSet};

mod channels;
mod deadlines;
use channels::Channels;

impl Kind {
    pub(super) fn contains_task(&self) -> bool {
        self.contains_task_kind(true)
    }

    pub(super) fn contains_task_control(&self) -> bool {
        self.contains_task_kind(false)
    }

    fn contains_task_kind(&self, include_file: bool) -> bool {
        let contains = |kind: &Self| kind.contains_task_kind(include_file);
        match self {
            Self::Task(_) | Self::Sender(_) | Self::Receiver(_) => true,
            Self::OwnedFile => include_file,
            Self::Transition(value)
            | Self::Branded(_, _, value)
            | Self::Secret(value)
            | Self::Option(value)
            | Self::Seq(value)
            | Self::Set(value)
            | Self::Dense(value, _) => contains(value),
            Self::Map(a, b) | Self::Result(a, b) => contains(a) || contains(b),
            Self::Tuple(items) => items.iter().any(contains),
            Self::Record(fields) => fields.iter().any(|(_, kind)| contains(kind)),
            _ => false,
        }
    }
}

impl TaskOp {
    pub(super) fn kind(self, operand: &Kind, result: Option<&Kind>) -> Result<Kind, String> {
        match self {
            Self::Scope | Self::Spawn => {
                let result = result.expect("callback block has a result");
                if result.contains_task() || result.has_stream() {
                    return Err("a task handle or stream cannot leave its owning scope".into());
                }
                if matches!(self, Self::Scope) {
                    return Ok(result.clone());
                }
                if !Kind::seq(Kind::String).accepts(operand) {
                    return Err(format!("spawn expects Seq String rights, got {operand}"));
                }
                Ok(Kind::Task(result.clone().into()))
            }
            Self::Join | Self::Cancel => {
                let Kind::Task(result) = operand else {
                    return Err(format!(
                        "{} expects a task ticket, got {operand}",
                        self.name()
                    ));
                };
                Ok(if matches!(self, Self::Join) {
                    Kind::Option(result.clone())
                } else {
                    Kind::Unit
                })
            }
            Self::Yield => Ok(Kind::Unit),
        }
    }
}

struct Job {
    body: Block,
    frame: Frame,
    ceiling: BTreeSet<Capability>,
    checkpoint: usize,
    next_child: u64,
}

enum Frame {
    Captured(Vec<(usize, Scalar)>),
    Parked(Vec<Scalar>),
}

#[derive(Default)]
struct Actor {
    path: Path,
    next_child: u64,
    running: Option<(u64, usize)>,
    owned_scope: Option<u64>,
    ceiling: Option<BTreeSet<Capability>>,
}

#[derive(Default)]
pub(super) struct Tasks {
    next_scope: u64,
    scopes: BTreeMap<u64, Scope<Job, Scalar>>,
    actor: Actor,
    active: usize,
    channels: Channels,
    timed_scopes: BTreeSet<u64>,
    network_deadline: Option<SocketDeadline>,
}

impl Tasks {
    pub(super) fn socket_owner(&self) -> SocketOwner {
        SocketOwner {
            path: self.actor.path.clone(),
            scope: self
                .actor
                .owned_scope
                .or(self.actor.running.map(|(scope, _)| scope)),
        }
    }

    pub(super) fn network_deadline(&self) -> Option<&SocketDeadline> {
        self.network_deadline.as_ref()
    }

    pub(super) fn in_task_scope(&self) -> bool {
        self.actor.owned_scope.is_some() || self.actor.running.is_some()
    }

    fn wake_timers(&mut self, timers: &[Timer]) {
        if timers.is_empty() {
            return;
        }
        for scope in self.scopes.values_mut() {
            scope.wake_timers(timers);
        }
    }

    pub(super) fn check_cancelled(&self) -> Result<(), Exit> {
        if self
            .actor
            .running
            .is_some_and(|(id, slot)| self.scopes[&id].cancelled(slot))
            || self
                .actor
                .owned_scope
                .is_some_and(|id| self.scopes[&id].failed())
        {
            Err(Exit::Cancelled)
        } else {
            Ok(())
        }
    }

    fn owned(&self, operation: &'static str) -> Result<u64, ExecutionFailure> {
        self.actor.owned_scope.ok_or_else(|| {
            ExecutionFailure::new(
                FailureClass::Precondition,
                operation,
                format!("{operation} requires a scope owned by the current task"),
            )
        })
    }

    fn spawn(
        &mut self,
        id: u64,
        rights: &[Scalar],
        body: Block,
        captured: Vec<(usize, Scalar)>,
    ) -> Result<Ticket, ExecutionFailure> {
        let mut ceiling = BTreeSet::new();
        for name in rights {
            let Scalar::String(name) = name else {
                unreachable!("spawn's rights are checked strings");
            };
            let capability = Capability::named(name).ok_or_else(|| {
                ExecutionFailure::new(
                    FailureClass::Precondition,
                    "spawn",
                    format!("unknown task capability '{name}'"),
                )
            })?;
            if self
                .actor
                .ceiling
                .as_ref()
                .is_none_or(|parent| parent.contains(&capability))
            {
                ceiling.insert(capability);
            }
        }
        let path = self
            .actor
            .path
            .child(self.actor.next_child)
            .ok_or_else(|| {
                ExecutionFailure::new(
                    FailureClass::ResourceLimit,
                    "spawn",
                    "task path exceeds depth 64",
                )
            })?;
        self.actor.next_child += 1;
        self.scopes.get_mut(&id).unwrap().spawn(
            path,
            Job {
                checkpoint: body.steps.start,
                body,
                frame: Frame::Captured(captured),
                ceiling,
                next_child: 0,
            },
        )
    }
}

impl Plan {
    fn cancel_task(
        scope: u64,
        ticket: Ticket,
        step: &Step,
        run: &mut Evaluation<'_, '_, '_>,
    ) -> Result<(), Exit> {
        let owning_scope = run.tasks.scopes.get_mut(&scope).unwrap();
        let stopped = owning_scope.cancel(&run.tasks.actor.path, ticket)?;
        if let Some(provider) = run.provider.as_deref_mut() {
            for timer in owning_scope.take_cancelled_timers() {
                provider.cancel_task_timer(timer);
            }
        }
        let mut cleanup =
            run.tasks
                .channels
                .receiver_exit(ticket, step, run.provider.as_deref_mut());
        if let Some(path) = stopped {
            if let Some(provider) = run.provider.as_deref_mut() {
                provider.close_task_sockets(&path);
            }
            cleanup.extend(run.tasks.channels.release_owner(
                &path,
                step,
                run.provider.as_deref_mut(),
            ));
        }
        let channels = &run.tasks.channels;
        run.tasks
            .scopes
            .get_mut(&scope)
            .unwrap()
            .wake(|wait| channels.ready(wait));
        match channels::combine_failures(cleanup) {
            Some(failure) => Err(failure.into()),
            None => Ok(()),
        }
    }

    pub(super) fn eval_task<const RECORD: bool>(
        &self,
        op: TaskOp,
        body: Option<&Block>,
        step: &Step,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        self.task_operation::<RECORD>(op, body, step, run, record)
            .map_err(|exit| match exit {
                Exit::Failure(mut failure) => {
                    if failure.declaration.is_none() {
                        failure.declaration = step.origin.clone().map(Box::new);
                        failure.call = step.call.clone().map(Box::new);
                    }
                    Exit::Failure(failure)
                }
                other => other,
            })
    }

    fn task_operation<const RECORD: bool>(
        &self,
        op: TaskOp,
        body: Option<&Block>,
        step: &Step,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        let src = step.src;
        match op {
            TaskOp::Scope => self.task_scope::<RECORD>(body.unwrap(), run, record),
            TaskOp::Spawn => {
                let id = run.tasks.owned(op.name())?;
                let Scalar::Seq(rights) = &run.values[src] else {
                    unreachable!("typed task rights")
                };
                let body = body.unwrap();
                let captured: Vec<_> = self.steps[body.steps.clone()]
                    .iter()
                    .flat_map(|step| std::iter::once(step.src).chain(step.op.operands()))
                    .chain([body.result])
                    .filter(|&slot| slot <= body.steps.start)
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .map(|slot| (slot, run.values[slot].clone()))
                    .collect();
                if captured
                    .iter()
                    .any(|(_, value)| matches!(value, Scalar::OwnedFile(..)))
                {
                    return Err(ExecutionFailure::new(
                        FailureClass::Precondition,
                        "spawn",
                        "move an owned file to a child through a file channel",
                    )
                    .into());
                }
                let receivers = captured
                    .iter()
                    .filter_map(|(_, value)| match value {
                        Scalar::Receiver(id) => Some(*id),
                        _ => None,
                    })
                    .collect::<BTreeSet<_>>();
                let ticket @ Ticket(scope, slot) =
                    run.tasks.spawn(id, rights, body.clone(), captured)?;
                run.tasks.channels.assign_receivers(ticket, receivers)?;
                Ok(Scalar::Task(scope, slot))
            }
            TaskOp::Join | TaskOp::Cancel => {
                let id = run.tasks.owned(op.name())?;
                let Scalar::Task(scope, slot) = run.values[src] else {
                    unreachable!("typed task ticket")
                };
                let ticket = Ticket(scope, slot);
                if matches!(op, TaskOp::Cancel) {
                    Self::cancel_task(id, ticket, step, run)?;
                    return Ok(Scalar::Unit);
                }
                loop {
                    if let Some(value) = run
                        .tasks
                        .scopes
                        .get_mut(&id)
                        .unwrap()
                        .join(&run.tasks.actor.path, ticket)?
                    {
                        return Ok(Scalar::Option(value.map(Into::into)));
                    }
                    if !self.task_turn::<RECORD>(id, run, record)? {
                        return Err(deadlock(op.name()).into());
                    }
                    run.tasks.check_cancelled()?;
                }
            }
            TaskOp::Yield => {
                if run.task_checkpoint.is_some()
                    && run
                        .provider
                        .as_ref()
                        .is_some_and(|provider| provider.schedules_tasks())
                {
                    // The virtual child saves its next instruction and lets
                    // the dispatcher choose again with this child runnable.
                    return Ok(Scalar::Unit);
                }
                if let Some((id, _)) = run.tasks.actor.running
                    && run.tasks.timed_scopes.contains(&id)
                    && run
                        .task_checkpoint
                        .is_some_and(|i| std::ptr::eq(step, &self.steps[i]))
                {
                    return Err(Exit::Yielded);
                }
                if let Some(id) = run.tasks.actor.owned_scope.or(run
                    .tasks
                    .actor
                    .running
                    .map(|(id, _)| id))
                {
                    if run.tasks.active >= 64 {
                        return Err(ExecutionFailure::new(
                            FailureClass::ResourceLimit,
                            "yield",
                            "task scopes and yields permit at most 64 active task frames",
                        )
                        .into());
                    }
                    self.dispatch_task::<RECORD>(id, false, None, run, record)?;
                    run.tasks.check_cancelled()?;
                }
                Ok(Scalar::Unit)
            }
        }
    }

    fn task_scope<const RECORD: bool>(
        &self,
        body: &Block,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        if run.tasks.active >= 64 {
            return Err(ExecutionFailure::new(
                FailureClass::ResourceLimit,
                "scope",
                "task scopes and yields permit at most 64 active task frames",
            )
            .into());
        }
        run.tasks.active += 1;
        let id = run.tasks.next_scope;
        run.tasks.next_scope += 1;
        let previous = run.tasks.actor.owned_scope.replace(id);
        run.tasks
            .scopes
            .insert(id, Scope::new(id, run.tasks.actor.path.clone()));
        let body_exit = self.evaluate_steps::<RECORD>(body.steps.clone(), run, record);
        let mut result = match body_exit {
            Ok(()) => Ok(run.values[body.result].clone()),
            Err(Exit::Return(value)) => Ok(value),
            Err(Exit::Failure(failure)) => {
                run.tasks.scopes.get_mut(&id).unwrap().owner_failed(failure);
                Err(Exit::Cancelled)
            }
            Err(Exit::Cancelled) => {
                run.tasks.scopes.get_mut(&id).unwrap().cancel_all();
                Err(Exit::Cancelled)
            }
            Err(Exit::Blocked(_) | Exit::Paused | Exit::Yielded | Exit::Sleeping(_)) => {
                unreachable!("a scope owner drives its own children")
            }
        };
        loop {
            match self.task_turn::<RECORD>(id, run, record) {
                Ok(true) => {}
                Ok(false) => break,
                Err(Exit::Failure(failure)) => {
                    run.tasks.scopes.get_mut(&id).unwrap().owner_failed(failure);
                    break;
                }
                Err(_) => unreachable!("dispatch only returns a checked failure"),
            }
        }
        let mut scope = run.tasks.scopes.remove(&id).unwrap();
        if scope.waiting() {
            scope.owner_failed(deadlock("scope"));
        }
        if let Some(provider) = run.provider.as_deref_mut() {
            provider.close_scope_sockets(id);
            for timer in scope.take_cancelled_timers() {
                provider.cancel_task_timer(timer);
            }
        }
        let step = &self.steps[body.steps.end];
        let cleanup = run
            .tasks
            .channels
            .close_scope(id, step, run.provider.as_deref_mut());
        run.tasks.actor.owned_scope = previous;
        run.tasks.active -= 1;
        if let Err(mut failure) = scope.finish() {
            for secondary in cleanup {
                failure.push_cleanup(secondary);
            }
            return Err(failure.into());
        }
        if !cleanup.is_empty()
            && let Ok(value) = &mut result
            && resources::is_modeled_error(value)
        {
            resources::attach_modeled_cleanup(value, step, "task.scope", cleanup);
        } else if let Some(failure) = channels::combine_failures(cleanup) {
            return Err(failure.into());
        }
        result
    }

    fn task_turn<const RECORD: bool>(
        &self,
        id: u64,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<bool, Exit> {
        self.dispatch_task::<RECORD>(id, true, None, run, record)
    }

    fn dispatch_task<const RECORD: bool>(
        &self,
        id: u64,
        advance: bool,
        deadline: Option<&Instant>,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<bool, Exit> {
        let virtual_turn = run
            .provider
            .as_ref()
            .is_some_and(|provider| provider.schedules_tasks());
        let job = if virtual_turn {
            let provider = run.provider.as_deref_mut().unwrap();
            let scope = run.tasks.scopes.get_mut(&id).unwrap();
            for timer in scope.take_cancelled_timers() {
                provider.cancel_task_timer(timer);
            }
            let timers = provider.admit_task_timers(false, deadline)?;
            run.tasks.wake_timers(&timers);
            while advance
                && run.tasks.scopes[&id].sleeping()
                && !run.tasks.scopes[&id].has_runnable()
            {
                let timers = provider.admit_task_timers(true, deadline)?;
                if timers.is_empty() {
                    break;
                }
                run.tasks.wake_timers(&timers);
            }
            let scope = run.tasks.scopes.get_mut(&id).unwrap();
            let (paths, slots): (Vec<_>, Vec<_>) = scope.runnable().into_iter().unzip();
            if paths.is_empty() {
                return Ok(false);
            }
            let selected = run.provider.as_deref_mut().unwrap().choose_task(paths)?;
            let slot = *slots.get(selected).ok_or_else(|| {
                ExecutionFailure::new(
                    FailureClass::Diagnostic,
                    "task.schedule",
                    "provider chose a non-runnable task",
                )
            })?;
            Some(scope.take_runnable(slot))
        } else {
            run.tasks.scopes.get_mut(&id).unwrap().next()
        };
        let Some((slot, path, mut job)) = job else {
            return Ok(false);
        };
        let actor = std::mem::replace(
            &mut run.tasks.actor,
            Actor {
                path,
                next_child: job.next_child,
                running: Some((id, slot)),
                ceiling: Some(job.ceiling.clone()),
                ..Actor::default()
            },
        );
        let values = match job.frame {
            Frame::Captured(captured) => {
                let mut values = vec![Scalar::Unit; run.values.len()];
                for (slot, value) in captured {
                    values[slot] = value;
                }
                values
            }
            Frame::Parked(values) => values,
        };
        let values = std::mem::replace(&mut run.values, values);
        let saved_ceiling = run.provider.as_deref_mut().and_then(|provider| {
            provider.set_task_path(&run.tasks.actor.path);
            provider.replace_task_ceiling(Some(job.ceiling.clone()))
        });
        run.tasks.active += 1;
        // The child itself already catches propagation. Expose the outer
        // Result region's statements as resumable without replaying its prefix.
        let body = if job.body.result == job.body.steps.end
            && let Some(Step {
                op: ScalarOp::Boundary(inner),
                ..
            }) = job
                .body
                .result
                .checked_sub(1)
                .and_then(|i| self.steps.get(i))
        {
            Block {
                steps: job.body.steps.start..inner.steps.end,
                result: inner.result,
            }
        } else {
            job.body.clone()
        };
        let exit = self.evaluate_steps_from::<RECORD>(
            body.steps,
            Some(&mut job.checkpoint),
            virtual_turn,
            run,
            record,
        );
        run.tasks.active -= 1;
        if let Some(provider) = run.provider.as_deref_mut() {
            provider.set_task_path(&actor.path);
            provider.replace_task_ceiling(saved_ceiling);
        }
        let job_values = std::mem::replace(&mut run.values, values);
        let exited = std::mem::replace(&mut run.tasks.actor, actor);
        job.next_child = exited.next_child;
        let mut outcome = match exit {
            Ok(()) => Ok(Some(job_values[body.result].clone())),
            Err(Exit::Return(value)) => Ok(Some(value)),
            Err(Exit::Cancelled) => Ok(None),
            Err(Exit::Failure(failure)) => Err(failure),
            Err(Exit::Blocked(wait)) => {
                job.frame = Frame::Parked(job_values);
                run.tasks.scopes.get_mut(&id).unwrap().park(slot, job, wait);
                return Ok(true);
            }
            Err(Exit::Paused) => {
                job.frame = Frame::Parked(job_values);
                run.tasks
                    .scopes
                    .get_mut(&id)
                    .unwrap()
                    .yield_ready(slot, job);
                return Ok(true);
            }
            Err(Exit::Yielded) => {
                let mut values = job_values;
                values[job.checkpoint + 1] = Scalar::Unit;
                job.checkpoint += 1;
                job.frame = Frame::Parked(values);
                run.tasks
                    .scopes
                    .get_mut(&id)
                    .unwrap()
                    .yield_ready(slot, job);
                return Ok(true);
            }
            Err(Exit::Sleeping(timer)) => {
                let mut values = job_values;
                values[job.checkpoint + 1] = Scalar::Unit;
                job.checkpoint += 1;
                job.frame = Frame::Parked(values);
                run.tasks
                    .scopes
                    .get_mut(&id)
                    .unwrap()
                    .sleep(slot, job, timer);
                return Ok(true);
            }
        };
        if let Some(provider) = run.provider.as_deref_mut() {
            provider.close_task_sockets(&exited.path);
        }
        let step = &self.steps[job.body.steps.end];
        let mut cleanup =
            run.tasks
                .channels
                .receiver_exit(Ticket(id, slot), step, run.provider.as_deref_mut());
        cleanup.extend(run.tasks.channels.release_owner(
            &exited.path,
            step,
            run.provider.as_deref_mut(),
        ));
        if !cleanup.is_empty() {
            match &mut outcome {
                Err(failure) => {
                    for secondary in cleanup {
                        failure.push_cleanup(secondary);
                    }
                }
                Ok(Some(value)) if resources::is_modeled_error(value) => {
                    resources::attach_modeled_cleanup(value, step, "task.child", cleanup);
                }
                _ => outcome = Err(channels::combine_failures(cleanup).expect("nonempty cleanup")),
            }
        }
        let channels = &run.tasks.channels;
        let scope = run.tasks.scopes.get_mut(&id).unwrap();
        scope.wake(|wait| channels.ready(wait));
        scope.complete(slot, outcome);
        Ok(true)
    }

    pub(super) fn virtual_sleep<const RECORD: bool>(
        &self,
        request: SleepRequest,
        step: &Step,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        let direct_child = run.task_checkpoint.is_some() && run.tasks.actor.owned_scope.is_none();
        if !direct_child && run.tasks.actor.owned_scope.is_none() {
            return Err(ExecutionFailure::unsupported_target(
                step.op.name(),
                "simulation",
                "blocking child sleep requires a direct child statement",
            )
            .into());
        }
        let timer = run
            .provider
            .as_deref_mut()
            .unwrap()
            .schedule_task_timer(request)
            .map_err(|error| resources::cleanup_failure(step, step.op.name(), error))?;
        if direct_child {
            return Err(Exit::Sleeping(timer));
        }
        let scope = run.tasks.actor.owned_scope.unwrap();
        let result = (|| {
            while run.provider.as_ref().unwrap().task_timer_pending(timer) {
                let provider = run.provider.as_deref_mut().unwrap();
                let arrivals = provider.admit_task_timers(false, None)?;
                run.tasks.wake_timers(&arrivals);
                if arrivals.contains(&timer) {
                    break;
                }
                if self.dispatch_task::<RECORD>(scope, false, None, run, record)? {
                    run.tasks.check_cancelled()?;
                } else {
                    let arrivals = run
                        .provider
                        .as_deref_mut()
                        .unwrap()
                        .admit_task_timers(true, None)?;
                    run.tasks.wake_timers(&arrivals);
                }
            }
            Ok(Scalar::Unit)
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

fn deadlock(operation: &str) -> ExecutionFailure {
    ExecutionFailure::new(
        FailureClass::Diagnostic,
        operation,
        "task scope cannot make progress: no runnable tasks",
    )
}

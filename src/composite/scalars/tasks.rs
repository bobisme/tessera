use super::{Block, Evaluation, Exit, Kind, Plan, Scalar, Step, resources};
use crate::modules::{Capability, Instant, ScopedFile, SocketDeadline, SocketOwner, TaskOp};
use crate::observe::coverage::ScalarEvent;
use crate::simulation::{SleepRequest, Timer};
use crate::task::{Path, Scope, Ticket};
use crate::{ExecutionFailure, FailureClass};
use std::collections::{BTreeMap, BTreeSet};

mod channels;
mod deadlines;
mod frames;
mod groups;
use channels::Channels;
use frames::Frame;
pub(super) use frames::{Lowering, step_reads};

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
            _ => unreachable!("group task lowered separately"),
        }
    }
}

struct Job {
    body: Block,
    frame: Frame,
    ceiling: BTreeSet<Capability>,
    next_child: u64,
    group: Option<u64>,
}

#[derive(Default)]
struct Actor {
    path: Path,
    next_child: u64,
    running: Option<(u64, usize)>,
    owned_scope: Option<u64>,
    ceiling: Option<BTreeSet<Capability>>,
    group: Option<u64>,
    /// Files open in this task's `withFile` callbacks, by scope position.
    /// Another task may be inside the same callback.
    files: BTreeMap<usize, Box<dyn ScopedFile>>,
}

#[derive(Default)]
pub(super) struct Tasks {
    next_scope: u64,
    scopes: BTreeMap<u64, Scope<Job, Scalar>>,
    scope_parents: BTreeMap<u64, (u64, usize)>,
    actor: Actor,
    active: usize,
    channels: Channels,
    timed_scopes: BTreeSet<u64>,
    /// Scopes and groups opened inside a `withFile` callback.
    file_scopes: BTreeSet<u64>,
    network_deadline: Option<SocketDeadline>,
    groups: BTreeMap<u64, groups::Group>,
    last_dispatched: Option<u64>,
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

    pub(super) fn open_file(&mut self, scope: usize, file: Box<dyn ScopedFile>) {
        assert!(
            self.actor.files.insert(scope, file).is_none(),
            "duplicate live file scope"
        );
    }

    pub(super) fn file(&mut self, scope: usize) -> &mut dyn ScopedFile {
        let file = self.actor.files.get_mut(&scope);
        file.expect("active file scope").as_mut()
    }

    pub(super) fn close_file(&mut self, scope: usize) -> Box<dyn ScopedFile> {
        self.actor.files.remove(&scope).expect("active file scope")
    }

    /// Whether the running step is inside a `withFile` callback, its own or
    /// one that encloses its task's scope. A file of any other task, which
    /// may be open at the moment, does not count.
    pub(super) fn in_file_scope(&self) -> bool {
        !self.actor.files.is_empty()
            || self
                .actor
                .running
                .is_some_and(|(scope, _)| self.file_scopes.contains(&scope))
    }

    fn mark_file_scope(&mut self, id: u64) {
        if self.in_file_scope() {
            self.file_scopes.insert(id);
        }
    }

    fn wake_timers(&mut self, timers: &[Timer]) {
        if timers.is_empty() {
            return;
        }
        for scope in self.scopes.values_mut() {
            scope.wake_timers(timers);
        }
        self.wake_group_timers(timers);
    }

    pub(super) fn check_cancelled(&self) -> Result<(), Exit> {
        self.check_running_cancelled()?;
        if self
            .actor
            .owned_scope
            .is_some_and(|id| self.scopes[&id].failed())
        {
            Err(Exit::Cancelled)
        } else {
            Ok(())
        }
    }

    fn check_running_cancelled(&self) -> Result<(), Exit> {
        let mut actor = self.actor.running;
        while let Some((scope, slot)) = actor {
            if self.scopes[&scope].cancelled(slot) || self.group_expired(scope) {
                return Err(Exit::Cancelled);
            }
            actor = self.scope_parents.get(&scope).copied();
        }
        Ok(())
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
        let ceiling = self.delegate("spawn", rights)?;
        self.start_child(id, "spawn", ceiling, body, captured)
    }

    fn delegate(
        &self,
        operation: &str,
        rights: &[Scalar],
    ) -> Result<BTreeSet<Capability>, ExecutionFailure> {
        let mut ceiling = BTreeSet::new();
        for name in rights {
            let Scalar::String(name) = name else {
                unreachable!("spawn's rights are checked strings");
            };
            let capability = Capability::named(name).ok_or_else(|| {
                ExecutionFailure::new(
                    FailureClass::Precondition,
                    operation,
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
        Ok(ceiling)
    }

    fn start_child(
        &mut self,
        id: u64,
        operation: &str,
        ceiling: BTreeSet<Capability>,
        body: Block,
        captured: Vec<(usize, Scalar)>,
    ) -> Result<Ticket, ExecutionFailure> {
        let path = self
            .actor
            .path
            .child(self.actor.next_child)
            .ok_or_else(|| {
                ExecutionFailure::new(
                    FailureClass::ResourceLimit,
                    operation,
                    "task path exceeds depth 64",
                )
            })?;
        self.actor.next_child += 1;
        let job = Job {
            frame: Frame::new(&body, captured),
            body,
            ceiling,
            next_child: 0,
            group: None,
        };
        self.scopes.get_mut(&id).unwrap().spawn(path, job)
    }
}

impl Plan {
    fn cancel_task(
        scope: u64,
        ticket: Ticket,
        step: &Step,
        run: &mut Evaluation<'_, '_, '_>,
    ) -> Result<(), Exit> {
        run.tasks
            .scopes
            .get_mut(&scope)
            .unwrap()
            .cancel(&run.tasks.actor.path, ticket)?;
        let mut cleanup =
            run.tasks
                .channels
                .receiver_exit(ticket, step, run.provider.as_deref_mut());
        cleanup.extend(Self::drain_cancelled(scope, step, run));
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

    fn drain_cancelled(
        id: u64,
        step: &Step,
        run: &mut Evaluation<'_, '_, '_>,
    ) -> Vec<ExecutionFailure> {
        let scope = run.tasks.scopes.get_mut(&id).unwrap();
        let timers = scope.take_cancelled_timers();
        let jobs = scope.take_cancelled_jobs();
        if let Some(provider) = run.provider.as_deref_mut() {
            for timer in timers {
                provider.cancel_task_timer(timer);
            }
        }
        let mut cleanup = Vec::new();
        for (slot, path, job) in jobs {
            if let Some(group) = job.group {
                cleanup.extend(Self::abort_group(group, step, run));
            }
            if let Some(provider) = run.provider.as_deref_mut() {
                provider.close_task_sockets(&path);
            }
            cleanup.extend(run.tasks.channels.receiver_exit(
                Ticket(id, slot),
                step,
                run.provider.as_deref_mut(),
            ));
            cleanup.extend(run.tasks.channels.release_owner(
                &path,
                step,
                run.provider.as_deref_mut(),
            ));
        }
        cleanup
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
                let captured: Vec<_> = self
                    .task_captures(body)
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
                    && run.tasks.actor.owned_scope.is_none()
                    && (run
                        .provider
                        .as_ref()
                        .is_some_and(|provider| provider.schedules_tasks())
                        || run
                            .tasks
                            .actor
                            .running
                            .is_some_and(|(id, _)| run.tasks.groups.contains_key(&id)))
                {
                    return Err(Exit::Yielded);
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
            _ => unreachable!("group task lowered separately"),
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
        run.tasks.mark_file_scope(id);
        let previous = run.tasks.actor.owned_scope.replace(id);
        if let Some(parent) = run.tasks.actor.running {
            run.tasks.scope_parents.insert(id, parent);
        }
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
            Err(
                Exit::Blocked(_)
                | Exit::Paused
                | Exit::Yielded
                | Exit::Sleeping(_)
                | Exit::JoiningGroup(_),
            ) => {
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
                Err(Exit::Cancelled) => {
                    run.tasks.scopes.get_mut(&id).unwrap().cancel_all();
                    result = Err(Exit::Cancelled);
                    break;
                }
                Err(_) => unreachable!("dispatch only returns a checked failure"),
            }
        }
        if run.tasks.scopes[&id].waiting() {
            run.tasks
                .scopes
                .get_mut(&id)
                .unwrap()
                .owner_failed(deadlock("scope"));
        }
        let step = &self.steps[body.steps.end];
        let mut cleanup = Self::drain_cancelled(id, step, run);
        let scope = run.tasks.scopes.remove(&id).unwrap();
        run.tasks.scope_parents.remove(&id);
        run.tasks.file_scopes.remove(&id);
        if let Some(provider) = run.provider.as_deref_mut() {
            provider.close_scope_sockets(id);
        }
        cleanup.extend(
            run.tasks
                .channels
                .close_scope(id, step, run.provider.as_deref_mut()),
        );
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
        let (id, job) = if virtual_turn {
            let provider = run.provider.as_deref_mut().unwrap();
            let timers = provider.admit_task_timers(false, deadline)?;
            run.tasks.wake_timers(&timers);
            run.tasks.check_running_cancelled()?;
            let mut scopes = run.tasks.dispatch_scopes(id);
            while advance
                && scopes.iter().any(|scope| {
                    run.tasks.scopes[scope].sleeping() || run.tasks.group_timer_pending(*scope)
                })
                && !scopes
                    .iter()
                    .any(|scope| run.tasks.scopes[scope].has_runnable())
            {
                let timers = run
                    .provider
                    .as_deref_mut()
                    .unwrap()
                    .admit_task_timers(true, deadline)?;
                if timers.is_empty() {
                    break;
                }
                run.tasks.wake_timers(&timers);
                run.tasks.check_running_cancelled()?;
                scopes = run.tasks.dispatch_scopes(id);
            }
            let mut runnable = Vec::new();
            for &scope in &scopes {
                runnable.extend(
                    run.tasks.scopes[&scope]
                        .runnable()
                        .into_iter()
                        .map(|(path, slot)| (path, (scope, slot))),
                );
            }
            runnable.sort_unstable();
            let (paths, slots): (Vec<_>, Vec<_>) = runnable.into_iter().unzip();
            if paths.is_empty() {
                return Ok(false);
            }
            let selected = run.provider.as_deref_mut().unwrap().choose_task(paths)?;
            let &(scope, slot) = slots.get(selected).ok_or_else(|| {
                ExecutionFailure::new(
                    FailureClass::Diagnostic,
                    "task.schedule",
                    "provider chose a non-runnable task",
                )
            })?;
            (
                scope,
                run.tasks
                    .scopes
                    .get_mut(&scope)
                    .unwrap()
                    .take_runnable(slot),
            )
        } else {
            let mut scopes = run.tasks.dispatch_scopes(id);
            if let Some(last) = run.tasks.last_dispatched {
                scopes.sort_by_key(|&scope| (scope <= last, scope));
            }
            let Some((scope, job)) = scopes.into_iter().find_map(|scope| {
                run.tasks
                    .scopes
                    .get_mut(&scope)
                    .unwrap()
                    .next()
                    .map(|job| (scope, job))
            }) else {
                return Ok(false);
            };
            run.tasks.last_dispatched = Some(scope);
            (scope, job)
        };
        let (slot, path, mut job) = job;
        let network_deadline = match run.tasks.child_network_deadline(id) {
            Ok(deadline) => deadline,
            Err(failure) => {
                run.tasks
                    .scopes
                    .get_mut(&id)
                    .unwrap()
                    .yield_ready(slot, job);
                return Err(failure.into());
            }
        };
        let network_deadline = std::mem::replace(&mut run.tasks.network_deadline, network_deadline);
        let actor = std::mem::replace(
            &mut run.tasks.actor,
            Actor {
                path,
                next_child: job.next_child,
                running: Some((id, slot)),
                ceiling: Some(job.ceiling.clone()),
                group: job.group,
                ..Actor::default()
            },
        );
        let values = job.frame.restore(run.values.len());
        let values = std::mem::replace(&mut run.values, values);
        let saved_ceiling = run.provider.as_deref_mut().and_then(|provider| {
            provider.set_task_path(&run.tasks.actor.path);
            provider.replace_task_ceiling(Some(job.ceiling.clone()))
        });
        run.tasks.active += 1;
        let scheduled = virtual_turn || run.tasks.groups.contains_key(&id);
        let exit = self.resume_task::<RECORD>(&mut job.frame, scheduled, run, record);
        run.tasks.active -= 1;
        run.tasks.network_deadline = network_deadline;
        if let Some(provider) = run.provider.as_deref_mut() {
            provider.set_task_path(&actor.path);
            provider.replace_task_ceiling(saved_ceiling);
        }
        run.values = values;
        let exited = std::mem::replace(&mut run.tasks.actor, actor);
        job.next_child = exited.next_child;
        job.group = exited.group;
        if !virtual_turn {
            run.tasks.host_group_turn(id);
        }
        let mut outcome = match exit {
            Ok(value) => Ok(Some(value)),
            Err(Exit::Return(value)) => Ok(Some(value)),
            Err(Exit::Cancelled) => Ok(None),
            Err(Exit::Failure(failure)) => Err(failure),
            Err(Exit::Blocked(wait)) => {
                run.tasks.scopes.get_mut(&id).unwrap().park(slot, job, wait);
                return Ok(true);
            }
            Err(Exit::Paused | Exit::Yielded) => {
                run.tasks
                    .scopes
                    .get_mut(&id)
                    .unwrap()
                    .yield_ready(slot, job);
                return Ok(true);
            }
            Err(Exit::Sleeping(timer)) => {
                run.tasks
                    .scopes
                    .get_mut(&id)
                    .unwrap()
                    .sleep(slot, job, timer);
                return Ok(true);
            }
            Err(Exit::JoiningGroup(group)) => {
                run.tasks
                    .scopes
                    .get_mut(&id)
                    .unwrap()
                    .park_group(slot, job, group);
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
        if let Some(group) = job.group {
            cleanup.extend(Self::abort_group(group, step, run));
        }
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
        run.tasks
            .scopes
            .get_mut(&id)
            .unwrap()
            .complete(slot, outcome);
        for failure in Self::drain_cancelled(id, step, run) {
            run.tasks
                .scopes
                .get_mut(&id)
                .unwrap()
                .cleanup_failed(failure);
        }
        let channels = &run.tasks.channels;
        run.tasks
            .scopes
            .get_mut(&id)
            .unwrap()
            .wake(|wait| channels.ready(wait));
        run.tasks.signal_group(id);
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

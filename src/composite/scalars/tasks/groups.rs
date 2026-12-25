use super::{
    Capability, Evaluation, Exit, Instant, Kind, Plan, Scalar, Scope, SocketDeadline, Step, Tasks,
    Ticket, Timer, channels, deadlines, deadlock, frames::step_reads, resources,
};
use crate::composite::scalars::{TaskGroup, items::Items, sums::snapshot};
use crate::modules::variants::LinkedTypes;
use crate::observe::coverage::ScalarEvent;
use crate::simulation::SleepRequest;
use crate::{ExecutionFailure, FailureClass};
use std::collections::BTreeSet;

impl TaskGroup {
    pub(in crate::composite::scalars) fn kind(
        &self,
        input: &Kind,
        slots: &[Kind],
    ) -> Result<Kind, String> {
        let name = self.op.name();
        if !Kind::seq(Kind::String).accepts(&slots[self.rights]) {
            return Err(format!("{name} expects Seq String rights"));
        }
        if let Some(limit) = self.limit
            && (!slots[limit].integer() || input.linear_element().is_none())
        {
            return Err(format!(
                "{name} expects an Int limit and a sequence or vector"
            ));
        }
        if self
            .deadline
            .is_some_and(|slot| slots[slot] != Kind::Instant)
        {
            return Err(format!("{name} requires a monotonic Instant"));
        }
        let result = if self.op.maps() {
            Kind::seq(slots[self.bodies[0].result].clone())
        } else {
            Kind::Tuple(
                self.bodies
                    .iter()
                    .map(|body| slots[body.result].clone())
                    .collect(),
            )
        };
        Ok(if self.op.timed() {
            Kind::Option(result.into())
        } else {
            result
        })
    }

    pub(in crate::composite::scalars) fn check_children(
        &self,
        input: usize,
        previous: &[Step],
        slots: &[Kind],
        linked: &LinkedTypes,
    ) -> Result<(), String> {
        let restricted = |kind: &Kind| kind.owns_beyond_memory(linked);
        if self.op.maps() && restricted(&slots[input]) {
            return Err(
                "a task group cannot receive task resources, streams or scoped origins".into(),
            );
        }
        for body in &self.bodies {
            if previous[body.steps.clone()]
                .iter()
                .flat_map(step_reads)
                .chain([body.result])
                .filter(|id| *id <= body.steps.start)
                .any(|id| restricted(&slots[id]))
            {
                return Err(
                    "a task group cannot capture task resources, streams or scoped origins".into(),
                );
            }
            if restricted(&slots[body.result]) {
                return Err(
                    "a task group result cannot contain task resources, streams or scoped origins"
                        .into(),
                );
            }
        }
        Ok(())
    }
}

struct Deadline {
    logical: Instant,
    socket: Option<SocketDeadline>,
    timer: Option<Timer>,
}

pub(super) struct Group {
    /// Only resumable owners are attached to the caller's dispatch tree.
    owner: Option<(u64, usize)>,
    ceiling: BTreeSet<Capability>,
    items: Option<Items<Scalar>>,
    limit: usize,
    next: usize,
    active: Vec<(usize, Ticket)>,
    output: Vec<Scalar>,
    deadline: Option<Deadline>,
    expired: bool,
    /// The result, once only children that release something are left.
    ended: Option<Result<Scalar, Exit>>,
}

impl Group {
    /// Whether its owner has a result, and waits only for what the children
    /// release.
    pub(super) fn leaves(&self) -> bool {
        self.ended.is_some()
    }

    /// The scope of the task that waits for this group.
    pub(super) fn owner(&self) -> Option<u64> {
        self.owner.map(|(scope, _)| scope)
    }

    /// An expired group runs nothing until its owner has cancelled it.
    fn stopped(&self) -> bool {
        self.expired && self.ended.is_none()
    }
}

impl Tasks {
    pub(super) fn dispatch_scopes(&self, root: u64) -> Vec<u64> {
        let mut scopes = Vec::new();
        if self.groups.get(&root).is_some_and(Group::stopped) {
            return scopes;
        }
        scopes.push(root);
        // Scope IDs increase down the tree; parents are seen before their children.
        for (&id, group) in self.groups.range(root..) {
            if !group.stopped()
                && group
                    .owner
                    .is_some_and(|(parent, _)| scopes.contains(&parent))
            {
                scopes.push(id);
            }
        }
        scopes
    }

    pub(super) fn signal_group(&mut self, id: u64) {
        if let Some(group) = self.groups.get(&id)
            && let Some((scope, slot)) = group.owner
        {
            self.scopes.get_mut(&scope).unwrap().wake_group(slot, id);
        }
    }

    pub(super) fn group_timer_pending(&self, id: u64) -> bool {
        self.groups
            .get(&id)
            .and_then(|group| group.deadline.as_ref())
            .is_some_and(|deadline| deadline.timer.is_some())
    }

    pub(super) fn group_expired(&self, scope: u64) -> bool {
        self.groups.get(&scope).is_some_and(|group| group.expired)
    }

    pub(super) fn wake_group_timers(&mut self, timers: &[Timer]) {
        let mut expired = Vec::new();
        for (&id, group) in &mut self.groups {
            if let Some(deadline) = &mut group.deadline
                && deadline
                    .timer
                    .is_some_and(|timer| timers.binary_search(&timer).is_ok())
            {
                deadline.timer = None;
                group.expired = true;
                expired.push(id);
            }
        }
        for id in expired {
            self.signal_group(id);
        }
    }

    /// The deadline for the sockets of a child that the current task runs,
    /// while it drives the scope `root`.
    pub(super) fn child_network_deadline(
        &self,
        root: u64,
        child: (u64, usize),
    ) -> Result<Option<SocketDeadline>, ExecutionFailure> {
        let mut effective: Option<SocketDeadline> = None;
        let mut add = |socket: Option<&SocketDeadline>| match (&mut effective, socket) {
            (Some(outer), Some(socket)) => outer.intersect(socket),
            (None, Some(socket)) => {
                effective = Some(socket.clone());
                Ok(())
            }
            (_, None) => Ok(()),
        };
        let (mut scope, mut slot) = child;
        loop {
            let group = self.groups.get(&scope);
            let deadline = group.and_then(|group| group.deadline.as_ref());
            add(deadline.and_then(|deadline| deadline.socket.as_ref()))?;
            if scope == root {
                add(self.network_deadline.as_ref())?;
                for wait in &self.timed {
                    if (wait.scope, wait.target) == (scope, Some(slot)) {
                        add(wait.socket.as_ref())?;
                    }
                }
                let older = self.actor.shield.is_some_and(|first| root < first);
                if older && !self.scopes[&scope].shielded(slot) {
                    add(self.actor.suspended_deadline.as_ref())?;
                }
                break;
            }
            if self.scopes[&scope].shielded(slot) {
                break;
            }
            let Some(owner) = group.and_then(|group| group.owner) else {
                break;
            };
            (scope, slot) = owner;
        }
        Ok(effective)
    }
}

impl Plan {
    pub(in crate::composite::scalars) fn eval_group<const RECORD: bool>(
        &self,
        spec: &TaskGroup,
        step: &Step,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        self.group_operation::<RECORD>(spec, step, run, record)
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

    fn group_operation<const RECORD: bool>(
        &self,
        spec: &TaskGroup,
        step: &Step,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        let resumable = run.tasks.actor.owned_scope.is_none()
            && run
                .task_checkpoint
                .is_some_and(|index| std::ptr::eq(&self.steps[index], step));
        let owner = if resumable {
            run.tasks.actor.running
        } else {
            None
        };
        let id = if let Some(id) = run.tasks.actor.group {
            id
        } else {
            let Some(group) = Self::new_group(spec, step, owner, run)? else {
                return Ok(Scalar::Option(None));
            };
            let id = run.tasks.next_scope;
            run.tasks.next_scope += 1;
            run.tasks.record_scope(id);
            run.tasks
                .scopes
                .insert(id, Scope::new_group(id, run.tasks.actor.path.clone()));
            run.tasks.groups.insert(id, group);
            run.tasks.actor.group = Some(id);
            id
        };
        let ended = run.tasks.groups.get_mut(&id).unwrap().ended.take();
        if let Some(result) = ended {
            let result = run.tasks.check_cancelled().and(result);
            return self.end_group::<RECORD>(id, result, resumable, step, run, record);
        }
        let result = (|| {
            loop {
                run.tasks.check_cancelled()?;
                if run.tasks.scopes[&id].failed() {
                    break Err(Exit::Cancelled);
                }
                if Self::group_expired(id, step, run)? {
                    run.tasks.scopes.get_mut(&id).unwrap().cancel_all();
                    break Ok(Scalar::Option(None));
                }
                if let Some(output) = self.advance_group(id, spec, run)? {
                    let value = if spec.op.maps() {
                        Scalar::Seq(output.into())
                    } else {
                        Scalar::Tuple(output.into())
                    };
                    break Ok(if spec.op.timed() {
                        Scalar::Option(Some(value.into()))
                    } else {
                        value
                    });
                }
                if resumable {
                    return Err(Exit::JoiningGroup(id));
                }
                if !self.task_turn::<RECORD>(id, run, record)? && !run.tasks.groups[&id].expired {
                    return Err(deadlock(spec.op.name()).into());
                }
            }
        })();
        if matches!(result, Err(Exit::JoiningGroup(_))) {
            return result;
        }
        let scope = run.tasks.scopes.get_mut(&id).unwrap();
        let result = match result {
            Err(Exit::Failure(failure)) => {
                scope.owner_failed(failure);
                Err(Exit::Cancelled)
            }
            Err(Exit::Cancelled) => {
                scope.cancel_all();
                Err(Exit::Cancelled)
            }
            other => other,
        };
        self.end_group::<RECORD>(id, result, resumable, step, run, record)
    }

    /// Finish a group that has its result. Cancelled children may still have
    /// to release what they hold.
    fn end_group<const RECORD: bool>(
        &self,
        id: u64,
        mut result: Result<Scalar, Exit>,
        resumable: bool,
        step: &Step,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        if run.tasks.scopes[&id].unfinished() {
            let group = run.tasks.groups.get_mut(&id).unwrap();
            let timer = group
                .deadline
                .as_mut()
                .and_then(|deadline| deadline.timer.take());
            if let (Some(timer), Some(provider)) = (timer, run.provider.as_deref_mut()) {
                provider.cancel_task_timer(timer);
            }
            if resumable {
                group.ended = Some(result);
                for failure in Self::drain_cancelled(id, step, run) {
                    let scope = run.tasks.scopes.get_mut(&id).unwrap();
                    scope.cleanup_failed(failure);
                }
                return Err(Exit::JoiningGroup(id));
            }
            group.ended = Some(Ok(Scalar::Unit)); // Its children can run again.
            let (cleanup, cancelled) =
                self.finish_children::<RECORD>(id, step.op.name(), step, run, record);
            for failure in cleanup {
                let scope = run.tasks.scopes.get_mut(&id).unwrap();
                scope.cleanup_failed(failure);
            }
            if cancelled {
                result = Err(Exit::Cancelled);
            }
        }
        run.tasks.actor.group = None;
        Self::finish_group(id, step, run).and(result)
    }

    fn new_group(
        spec: &TaskGroup,
        step: &Step,
        owner: Option<(u64, usize)>,
        run: &mut Evaluation<'_, '_, '_>,
    ) -> Result<Option<Group>, Exit> {
        let limit = if let Some(slot) = spec.limit {
            let Scalar::Int(limit) = &run.values[slot] else {
                unreachable!("typed limit")
            };
            let max = crate::task::MAX_CHILDREN;
            let limit = limit.word_or_error().ok();
            let Some(limit) = limit.filter(|limit| (1..=max as i64).contains(limit)) else {
                return Err(ExecutionFailure::new(
                    FailureClass::Precondition,
                    spec.op.name(),
                    format!("task concurrency limit must be between 1 and {max}"),
                )
                .into());
            };
            limit as usize
        } else {
            2
        };
        let Scalar::Seq(rights) = &run.values[spec.rights] else {
            unreachable!("typed group rights")
        };
        let ceiling = run.tasks.delegate(spec.op.name(), rights)?;
        let items = spec.item.map(|_| snapshot(&run.values[step.src]));
        let count = items
            .as_ref()
            .map_or(spec.bodies.len(), |items| items.len());
        let deadline = if let Some(slot) = spec.deadline {
            let Scalar::Instant(logical) = run.values[slot].clone() else {
                unreachable!("typed group deadline")
            };
            let provider = run.provider.as_deref_mut().expect("clock bindings");
            let (time, socket) = deadlines::sample(provider, step, &logical)?;
            if !time.is_lt() {
                return Ok(None);
            }
            let timer = if count != 0 {
                Some(
                    provider
                        .schedule_task_timer(SleepRequest::Until(logical.clone()))
                        .map_err(|error| resources::cleanup_failure(step, spec.op.name(), error))?,
                )
            } else {
                None
            };
            Some(Deadline {
                logical,
                socket,
                timer,
            })
        } else {
            None
        };
        Ok(Some(Group {
            owner,
            ceiling,
            items,
            limit,
            next: 0,
            active: Vec::new(),
            output: vec![Scalar::Unit; count],
            deadline,
            expired: false,
            ended: None,
        }))
    }

    fn group_expired(id: u64, step: &Step, run: &mut Evaluation<'_, '_, '_>) -> Result<bool, Exit> {
        let group = run.tasks.groups.get_mut(&id).unwrap();
        if group.expired {
            return Ok(true);
        }
        let Some(deadline) = group.deadline.as_ref() else {
            return Ok(false);
        };
        let provider = run.provider.as_deref_mut().unwrap();
        if provider.schedules_tasks() {
            // Its timer can be due but not admitted yet if the clock jumped.
            group.expired = provider
                .task_deadline_passed(&deadline.logical)
                .map_err(|error| resources::cleanup_failure(step, step.op.name(), error))?;
        } else {
            let (time, socket) = deadlines::sample(provider, step, &deadline.logical)?;
            group.deadline.as_mut().unwrap().socket = socket;
            group.expired = !time.is_lt();
        }
        Ok(group.expired)
    }

    fn advance_group(
        &self,
        id: u64,
        spec: &TaskGroup,
        run: &mut Evaluation<'_, '_, '_>,
    ) -> Result<Option<Vec<Scalar>>, Exit> {
        let group = run.tasks.groups.get_mut(&id).unwrap();
        let scope = run.tasks.scopes.get_mut(&id).unwrap();
        let mut waiting = Vec::with_capacity(group.active.len());
        let mut cancelled = None;
        for (index, ticket) in group.active.drain(..) {
            match scope.join(&run.tasks.actor.path, ticket)? {
                Some(Some(value)) => group.output[index] = value,
                Some(None) => {
                    cancelled = Some(ticket);
                    break;
                }
                None => waiting.push((index, ticket)),
            }
        }
        group.active = waiting;
        if let Some(ticket) = cancelled {
            run.tasks.end_join(ticket)?;
            return Err(Exit::Cancelled);
        }
        loop {
            let group = &run.tasks.groups[&id];
            if group.active.len() == group.limit || group.next == group.output.len() {
                break;
            }
            let index = group.next;
            let body = &spec.bodies[if spec.op.maps() { 0 } else { index }];
            let mut captured: Vec<_> = self
                .task_captures(body)
                .into_iter()
                .map(|slot| (slot, run.values[slot].clone()))
                .collect();
            if let Some(item) = spec.item {
                captured.push((
                    item,
                    group
                        .items
                        .as_ref()
                        .unwrap()
                        .nth(index)
                        .expect("counted items"),
                ));
            }
            let ceiling = group.ceiling.clone();
            let ticket =
                run.tasks
                    .start_child(id, spec.op.name(), ceiling, body.clone(), captured)?;
            let group = run.tasks.groups.get_mut(&id).unwrap();
            group.next += 1;
            group.active.push((index, ticket));
        }
        let group = run.tasks.groups.get_mut(&id).unwrap();
        Ok(group
            .active
            .is_empty()
            .then(|| std::mem::take(&mut group.output)))
    }

    fn finish_group(id: u64, step: &Step, run: &mut Evaluation<'_, '_, '_>) -> Result<(), Exit> {
        let group = run.tasks.groups.remove(&id).unwrap();
        run.tasks.forget_scope(id);
        if let Some(provider) = run.provider.as_deref_mut() {
            if let Some(deadline) = group.deadline {
                provider.observe_deadline(&deadline.logical);
                if let Some(timer) = deadline.timer {
                    provider.cancel_task_timer(timer);
                }
            }
            provider.close_scope_sockets(id);
        }
        let mut cleanup = Self::drain_cancelled(id, step, run);
        cleanup.extend(
            run.tasks
                .channels
                .close_scope(id, step, run.provider.as_deref_mut()),
        );
        match run.tasks.scopes.remove(&id).unwrap().finish() {
            Err(mut failure) => {
                for secondary in cleanup {
                    failure.push_cleanup(secondary);
                }
                Err(failure.into())
            }
            Ok(()) => {
                channels::combine_failures(cleanup).map_or(Ok(()), |failure| Err(failure.into()))
            }
        }
    }

    pub(super) fn abort_group(
        id: u64,
        step: &Step,
        run: &mut Evaluation<'_, '_, '_>,
    ) -> Vec<ExecutionFailure> {
        run.tasks.scopes.get_mut(&id).unwrap().abandon();
        match Self::finish_group(id, step, run) {
            Ok(()) => Vec::new(),
            Err(Exit::Failure(failure)) => vec![failure],
            Err(_) => unreachable!("group cleanup only yields checked failures"),
        }
    }
}

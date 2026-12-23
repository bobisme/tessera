use super::{
    Capability, Evaluation, Exit, Instant, Kind, Plan, Scalar, Scope, SocketDeadline, Step, Tasks,
    Ticket, Timer, channels, deadlines, deadlock, frames::step_reads, resources,
};
use crate::composite::scalars::{TaskGroup, sums::linear_items};
use crate::modules::variants::LinkedTypes;
use crate::observe::coverage::ScalarEvent;
use crate::simulation::SleepRequest;
use crate::{ExecutionFailure, FailureClass};
use std::{collections::BTreeSet, sync::Arc};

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
        let restricted = |kind: &Kind| {
            kind.contains_resource(linked, |kind| {
                matches!(
                    kind,
                    Kind::Task(_)
                        | Kind::Sender(_)
                        | Kind::Receiver(_)
                        | Kind::OwnedFile
                        | Kind::NetHandle
                        | Kind::Stream(..)
                        | Kind::Branded(..)
                )
            })
        };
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
    items: Option<Arc<[Scalar]>>,
    limit: usize,
    next: usize,
    active: Vec<(usize, Ticket)>,
    output: Vec<Scalar>,
    deadline: Option<Deadline>,
    expired: bool,
    needs_owner: bool,
}

impl Tasks {
    pub(super) fn dispatch_scopes(&self, root: u64) -> Vec<u64> {
        let mut scopes = Vec::new();
        if self
            .groups
            .get(&root)
            .is_some_and(|group| group.expired || group.needs_owner)
        {
            return scopes;
        }
        scopes.push(root);
        // Scope IDs increase down the tree; parents are seen before their children.
        for (&id, group) in self.groups.range(root..) {
            if !group.expired
                && !group.needs_owner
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

    pub(super) fn host_group_turn(&mut self, mut id: u64) {
        while let Some(group) = self.groups.get_mut(&id) {
            let parent = group.owner;
            if group.deadline.is_some() {
                group.needs_owner = true;
                self.signal_group(id);
            }
            let Some((scope, _)) = parent else { break };
            id = scope;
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

    pub(super) fn child_network_deadline(
        &self,
        mut scope: u64,
    ) -> Result<Option<SocketDeadline>, ExecutionFailure> {
        let mut effective = self.network_deadline.clone();
        while let Some(group) = self.groups.get(&scope) {
            if let Some(socket) = group
                .deadline
                .as_ref()
                .and_then(|deadline| deadline.socket.as_ref())
            {
                if let Some(outer) = &mut effective {
                    outer.intersect(socket)?;
                } else {
                    effective = Some(socket.clone());
                }
            }
            let Some((parent, _)) = group.owner else {
                break;
            };
            scope = parent;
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
            run.tasks.mark_file_scope(id);
            if let Some(parent) = run.tasks.actor.running {
                run.tasks.scope_parents.insert(id, parent);
            }
            run.tasks
                .scopes
                .insert(id, Scope::new_group(id, run.tasks.actor.path.clone()));
            run.tasks.groups.insert(id, group);
            run.tasks.actor.group = Some(id);
            id
        };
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
        run.tasks.actor.group = None;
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
        let cleanup = Self::finish_group(id, step, run);
        cleanup.and(result)
    }

    fn new_group(
        spec: &TaskGroup,
        step: &Step,
        owner: Option<(u64, usize)>,
        run: &mut Evaluation<'_, '_, '_>,
    ) -> Result<Option<Group>, Exit> {
        let limit = if let Some(slot) = spec.limit {
            let Scalar::Int(limit) = run.values[slot] else {
                unreachable!("typed limit")
            };
            let max = crate::task::MAX_CHILDREN;
            if !(1..=max as i64).contains(&limit) {
                return Err(ExecutionFailure::new(
                    FailureClass::Precondition,
                    spec.op.name(),
                    format!("task concurrency limit must be between 1 and {max}"),
                )
                .into());
            }
            limit as usize
        } else {
            2
        };
        let Scalar::Seq(rights) = &run.values[spec.rights] else {
            unreachable!("typed group rights")
        };
        let ceiling = run.tasks.delegate(spec.op.name(), rights)?;
        let items = spec
            .item
            .map(|_| linear_items(&run.values[step.src]).clone());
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
            let timer = if provider.schedules_tasks() && count != 0 {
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
            needs_owner: false,
        }))
    }

    fn group_expired(id: u64, step: &Step, run: &mut Evaluation<'_, '_, '_>) -> Result<bool, Exit> {
        let group = run.tasks.groups.get_mut(&id).unwrap();
        group.needs_owner = false;
        if group.expired {
            return Ok(true);
        }
        let Some(deadline) = group.deadline.as_ref() else {
            return Ok(false);
        };
        let provider = run.provider.as_deref_mut().unwrap();
        if !provider.schedules_tasks() {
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
        for (index, ticket) in group.active.drain(..) {
            match scope.join(&run.tasks.actor.path, ticket)? {
                Some(Some(value)) => group.output[index] = value,
                Some(None) => return Err(Exit::Cancelled),
                None => waiting.push((index, ticket)),
            }
        }
        group.active = waiting;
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
                captured.push((item, group.items.as_ref().unwrap()[index].clone()));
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
        run.tasks.scope_parents.remove(&id);
        run.tasks.file_scopes.remove(&id);
        if let Some(provider) = run.provider.as_deref_mut() {
            if let Some(timer) = group.deadline.and_then(|deadline| deadline.timer) {
                provider.cancel_task_timer(timer);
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
        run.tasks.scopes.get_mut(&id).unwrap().cancel_all();
        match Self::finish_group(id, step, run) {
            Ok(()) => Vec::new(),
            Err(Exit::Failure(failure)) => vec![failure],
            Err(_) => unreachable!("group cleanup only yields checked failures"),
        }
    }
}

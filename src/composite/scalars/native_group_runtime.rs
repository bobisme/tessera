use super::*;

pub(super) struct Group {
    pub(super) owner: Option<Ticket>,
    pub(super) deadline: Option<Instant>,
    pub(super) expired: bool,
    /// It has its result, and only children that release something are left.
    pub(super) ended: bool,
    /// Whether its children can have something to release.
    pub(super) brackets: bool,
}

impl Group {
    /// Whether a deadline is still ahead.
    pub(super) fn timed(&self) -> bool {
        self.deadline.is_some() && !self.expired && !self.ended
    }

    /// An expired group runs nothing until its owner has cancelled it.
    fn stopped(&self) -> bool {
        self.expired && !self.ended
    }
}

pub(super) fn combine_failures(failures: Vec<NativeFailure>) -> Option<NativeFailure> {
    let mut failures = failures.into_iter();
    let mut primary = failures.next()?;
    for failure in failures {
        primary.push_cleanup(failure);
    }
    Some(primary)
}

pub(super) fn earliest(
    current: Option<Instant>,
    other: Option<&Instant>,
    site: Site,
) -> Result<Option<Instant>> {
    if let Some(other) = other
        && match &current {
            Some(current) => current
                .reached(other)
                .map_err(|failure| failure.at_site(site))?,
            None => true,
        }
    {
        return Ok(Some(other.clone()));
    }
    Ok(current)
}

impl<'a> Scheduler<'a> {
    pub(super) fn start_child(
        &mut self,
        id: u64,
        rights: BTreeSet<String>,
        body: Body<'a>,
        site: Site,
    ) -> Result<Ticket> {
        let path = self
            .actor
            .path
            .child(self.actor.next_child)
            .ok_or_else(|| site.fail(FailureClass::ResourceLimit, "task path exceeds depth 64"))?;
        self.actor.next_child += 1;
        let intake = self.actor.intake;
        let ticket = self
            .scopes
            .get_mut(&id)
            .unwrap()
            .spawn(
                path,
                Job {
                    body,
                    rights,
                    next_child: 0,
                    group: None,
                },
            )
            .map_err(|failure| failure.at_site(site))?;
        let scope = self.scopes.get_mut(&id).unwrap();
        scope.start_in(ticket.1, intake);
        if let Some(first) = self.actor.shield {
            scope.shield(ticket.1, self.actor.releases, id < first);
        }
        Ok(ticket)
    }

    pub(super) fn dispatch_scopes(&self, root: u64) -> Vec<u64> {
        if self.groups.get(&root).is_some_and(Group::stopped) {
            return Vec::new();
        }
        let mut scopes = vec![root];
        for (&id, group) in self.groups.range(root..) {
            if !group.stopped() && group.owner.is_some_and(|owner| scopes.contains(&owner.0)) {
                scopes.push(id);
            }
        }
        scopes
    }

    /// Remember what the scope `id` was opened in.
    pub(super) fn record_scope(&mut self, id: u64) {
        if let Some(parent) = self.actor.running {
            self.parents.insert(id, parent);
        }
    }

    /// Wake the tasks whose timers are due, and then the owners of groups
    /// whose deadlines are due. Return the next time to look, up to `limit`.
    pub(super) fn wake_due(
        &mut self,
        now: &Instant,
        limit: Option<&Instant>,
        site: Site,
    ) -> Result<Option<Instant>> {
        let mut next = limit.cloned();
        let mut due = |deadline: &Instant| -> Result<bool> {
            if let Some(limit) = limit
                && !limit.reached(deadline).map_err(at(site))?
            {
                return Ok(false);
            }
            let due = now.reached(deadline).map_err(at(site))?;
            if !due {
                next = earliest(next.take(), Some(deadline), site)?;
            }
            Ok(due)
        };
        let mut arrived = std::mem::take(&mut self.ready);
        arrived.retain(|timer| self.timers.contains_key(timer));
        for (&timer, (_, deadline)) in &self.timers {
            if due(deadline)? {
                arrived.push(timer);
            }
        }
        arrived.sort_unstable();
        arrived.dedup();
        let mut expired = Vec::new();
        for (&id, group) in self.groups.iter().filter(|(_, group)| group.timed()) {
            if due(group.deadline.as_ref().expect("a timed group"))? {
                expired.push(id);
            }
        }
        for timer in &arrived {
            self.timers.remove(timer);
        }
        for scope in self.scopes.values_mut() {
            scope.wake_timers(&arrived);
        }
        for id in expired {
            self.groups.get_mut(&id).unwrap().expired = true;
            self.signal_group(id);
        }
        Ok(next)
    }

    /// The earliest timed join that will cancel the current task or a task
    /// that waits for it, if the current wait ends after its deadline. The
    /// wait ends at `until`, or at an unknown time. Outer joins come first
    /// when deadlines are equal.
    pub(super) fn enclosing_join(
        &self,
        until: Option<&Instant>,
        site: Site,
    ) -> Result<Option<(usize, Instant)>> {
        if self.timed.is_empty() {
            return Ok(None);
        }
        let ancestors: Vec<_> = self.cancelling_ancestors().collect();
        let mut earliest: Option<(usize, &Instant)> = None;
        for (index, wait) in self.timed.iter().enumerate() {
            if wait
                .target
                .is_some_and(|target| ancestors.contains(&target))
                && match until {
                    Some(until) => !wait.deadline.reached(until).map_err(at(site))?,
                    None => true,
                }
                && match earliest {
                    Some((_, deadline)) => !wait.deadline.reached(deadline).map_err(at(site))?,
                    None => true,
                }
            {
                earliest = Some((index, &wait.deadline));
            }
        }
        Ok(earliest.map(|(index, deadline)| (index, deadline.clone())))
    }

    pub(super) fn expire_join(&mut self, index: usize) -> NativeFailure {
        let wait = &mut self.timed[index];
        wait.expired = true;
        let Ticket(scope, slot) = wait.target.expect("a timed join");
        self.scopes.get_mut(&scope).unwrap().request_cancel(slot);
        task_cancelled()
    }

    pub(super) fn select_scope(&self, mut scopes: Vec<u64>) -> Option<u64> {
        if let Some(last) = self.last_dispatched {
            scopes.sort_by_key(|&id| (id <= last, id));
        }
        scopes.into_iter().find(|id| self.scopes[id].has_runnable())
    }

    /// The time budget for the network operations of a child that the current
    /// task runs, while it drives the scope `root`.
    pub(super) fn effective_deadline(
        &self,
        root: u64,
        child: Ticket,
        site: Site,
    ) -> Result<Option<Instant>> {
        let mut deadline = None;
        let Ticket(mut scope, mut slot) = child;
        loop {
            let group = self.groups.get(&scope);
            let limit = group.and_then(|group| group.deadline.as_ref());
            deadline = earliest(deadline, limit, site)?;
            if scope == root {
                deadline = earliest(deadline, self.deadline.as_ref(), site)?;
                for wait in &self.timed {
                    if wait.target == Some(Ticket(scope, slot)) {
                        deadline = earliest(deadline, Some(&wait.deadline), site)?;
                    }
                }
                let older = self.actor.shield.is_some_and(|first| root < first);
                if older && !self.scopes[&scope].shielded(slot) {
                    let suspended = self.actor.suspended_deadline.as_ref();
                    deadline = earliest(deadline, suspended, site)?;
                }
                break;
            }
            if self.scopes[&scope].shielded(slot) {
                break;
            }
            let Some(owner) = group.and_then(|group| group.owner) else {
                break;
            };
            Ticket(scope, slot) = owner;
        }
        Ok(deadline)
    }

    pub(super) fn signal_group(&mut self, id: u64) {
        if let Some(owner) = self.groups.get(&id).and_then(|group| group.owner) {
            self.scopes
                .get_mut(&owner.0)
                .unwrap()
                .wake_group(owner.1, id);
        }
    }
}

impl<'a, 'p: 'a> Context<'a, 'p> {
    /// Wait until `deadline`, or until a socket is ready that a task waits for.
    pub(super) fn wait_until(&self, deadline: &Instant, site: Site) -> Result<()> {
        #[cfg(feature = "network")]
        if self.look_at_sockets(deadline, site)? {
            return Ok(());
        }
        self.with_binding(|binding| {
            binding
                .provider
                .sleep_until(deadline)
                .map_err(|failure| failure.at_site(site))?;
            let now = binding
                .provider
                .monotonic_now()
                .map_err(|failure| failure.at_site(site))?;
            if !now
                .reached(deadline)
                .map_err(|failure| failure.at_site(site))?
            {
                return Err(site.fail(
                    FailureClass::HostAbort,
                    "timer returned before the deadline",
                ));
            }
            Ok(())
        })
    }

    /// Drop the cancelled children of a scope with everything they own.
    pub(super) fn drain_cancelled(&self, id: u64) -> Vec<NativeFailure> {
        let runtime = self.runtime();
        let cancelled = {
            let mut state = runtime.scheduler.borrow_mut();
            state.cancel_timers(id);
            state.scopes.get_mut(&id).unwrap().take_cancelled_jobs()
        };
        let mut cleanup = Vec::new();
        for (slot, path, job) in cancelled {
            {
                let mut state = runtime.scheduler.borrow_mut();
                state.receiver_exit(Ticket(id, slot));
                if let Some(group) = job.group {
                    state.scopes.get_mut(&group).unwrap().abandon();
                }
            }
            if let Some(group) = job.group {
                cleanup.extend(self.finish_scope(group, Vec::new()).err());
            }
            #[cfg(feature = "network")]
            runtime.binding.borrow_mut().close_task_sockets(&path);
            drop(job);
        }
        cleanup
    }

    pub(super) fn finish_scope(&self, id: u64, mut cleanup: Vec<NativeFailure>) -> Result<()> {
        cleanup.extend(self.drain_cancelled(id));
        let runtime = self.runtime();
        let mut state = runtime.scheduler.borrow_mut();
        let scope = state.scopes.remove(&id).unwrap();
        state.parents.remove(&id);
        state.groups.remove(&id);
        state.channels.retain(|_, channel| channel.scope != id);
        #[cfg(feature = "network")]
        runtime.binding.borrow_mut().close_scope_sockets(id);
        match scope.finish() {
            Ok(()) => combine_failures(cleanup).map_or(Ok(()), Err),
            Err(mut failure) => {
                for secondary in cleanup {
                    failure.push_cleanup(secondary);
                }
                Err(failure)
            }
        }
    }

    pub(in crate::scalar) async fn group(
        &self,
        count: usize,
        limit: Option<&Scalar>,
        rights: &Scalar,
        deadline: Option<&Scalar>,
        brackets: bool,
        site: Site,
        mut body: impl FnMut(usize) -> Body<'a>,
    ) -> Result<Scalar> {
        let is_map = limit.is_some();
        let limit = match limit {
            Some(Scalar::Int(limit)) => usize::try_from(*limit)
                .ok()
                .filter(|limit| (1..=MAX_CHILDREN).contains(limit))
                .ok_or_else(|| {
                    site.fail(
                        FailureClass::Precondition,
                        format!("task concurrency limit must be between 1 and {MAX_CHILDREN}"),
                    )
                })?,
            Some(_) => unreachable!(),
            None => 2,
        };
        let ceiling = self.delegate(rights, site)?;
        let deadline = deadline.map(|value| {
            let Scalar::Instant(deadline) = value else {
                unreachable!()
            };
            deadline
        });
        if let Some(deadline) = deadline
            && !self.sample(deadline, site)?.is_lt()
        {
            return Ok(option(None));
        }
        let runtime = self.runtime();
        let (id, owner, path) = {
            let mut state = runtime.scheduler.borrow_mut();
            let id = state.next_scope;
            state.next_scope += 1;
            let owner = state.actor.running.filter(|_| state.actor.owned.is_none());
            let path = state.actor.path.clone();
            state.scopes.insert(id, Scope::new_group(id, path.clone()));
            state.record_scope(id);
            state.groups.insert(
                id,
                Group {
                    owner,
                    deadline: deadline.cloned(),
                    expired: false,
                    ended: false,
                    brackets,
                },
            );
            (id, owner, path)
        };
        let mut result = async {
            let mut output = vec![Scalar::Unit; count];
            let mut active = Vec::<(usize, Ticket)>::new();
            let mut next = 0;
            loop {
                self.check()?;
                if runtime.scheduler.borrow().scopes[&id].failed() {
                    return Err(task_cancelled());
                }
                if let Some(deadline) = deadline
                    && !self.sample(deadline, site)?.is_lt()
                {
                    runtime
                        .scheduler
                        .borrow_mut()
                        .scopes
                        .get_mut(&id)
                        .unwrap()
                        .cancel_all();
                    return Ok(option(None));
                }
                {
                    let mut state = runtime.scheduler.borrow_mut();
                    let scope = state.scopes.get_mut(&id).unwrap();
                    let mut waiting = Vec::with_capacity(active.len());
                    for (index, ticket) in active.drain(..) {
                        match scope
                            .join(&path, ticket)
                            .map_err(|failure| failure.at_site(site))?
                        {
                            Some(Some(value)) => output[index] = value,
                            Some(None) => {
                                state.end_join(ticket)?;
                                return Err(task_cancelled());
                            }
                            None => waiting.push((index, ticket)),
                        }
                    }
                    active = waiting;
                    while active.len() < limit && next < count {
                        let ticket = state.start_child(id, ceiling.clone(), body(next), site)?;
                        active.push((next, ticket));
                        next += 1;
                    }
                }
                if active.is_empty() {
                    let value = if is_map {
                        Scalar::Seq(output.into())
                    } else {
                        Scalar::Tuple(output.into())
                    };
                    return Ok(if deadline.is_some() {
                        option(Some(value))
                    } else {
                        value
                    });
                }
                if owner.is_some() {
                    self.park(Park::Group(id)).await?;
                } else if !self.turn(id, Idle::NextTimer, None, site)?
                    && !runtime.scheduler.borrow().groups[&id].expired
                {
                    return Err(deadlock(site));
                }
            }
        }
        .await;
        if let Err(failure) = &result {
            let mut state = runtime.scheduler.borrow_mut();
            let scope = state.scopes.get_mut(&id).unwrap();
            if is_cancelled(failure) {
                scope.cancel_all();
            } else {
                scope.owner_failed(failure.clone());
            }
        }
        // Cancelled children may still have to release what they hold.
        while runtime.scheduler.borrow().scopes[&id].unfinished() {
            {
                let mut state = runtime.scheduler.borrow_mut();
                state.groups.get_mut(&id).unwrap().ended = true;
            }
            if owner.is_some() {
                self.drop_cancelled_into(id);
                runtime.scheduler.borrow_mut().actor.on_stop = Some(OnStop::GoOn);
                self.park(Park::Group(id)).await?;
                result = self.check().and(result);
                continue;
            }
            let (cleanup, cancelled) = self.finish_children(id, site);
            let mut state = runtime.scheduler.borrow_mut();
            for failure in cleanup {
                let scope = state.scopes.get_mut(&id).unwrap();
                scope.cleanup_failed(failure);
            }
            if cancelled {
                result = Err(task_cancelled());
            }
        }
        self.finish_scope(id, Vec::new())?;
        result
    }
}

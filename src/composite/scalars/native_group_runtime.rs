use super::*;

pub(super) struct Group {
    pub(super) owner: Option<Ticket>,
    pub(super) deadline: Option<Instant>,
    pub(super) expired: bool,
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
        self.scopes
            .get_mut(&id)
            .unwrap()
            .spawn(
                path,
                Job {
                    body,
                    rights,
                    next_child: 0,
                },
            )
            .map_err(|failure| failure.at_site(site))
    }

    pub(super) fn dispatch_scopes(&self, root: u64) -> Vec<u64> {
        if self.groups.get(&root).is_some_and(|group| group.expired) {
            return Vec::new();
        }
        let mut scopes = vec![root];
        for (&id, group) in self.groups.range(root..) {
            if !group.expired && group.owner.is_some_and(|owner| scopes.contains(&owner.0)) {
                scopes.push(id);
            }
        }
        scopes
    }

    pub(super) fn select_scope(&self, mut scopes: Vec<u64>) -> Option<u64> {
        if let Some(last) = self.last_dispatched {
            scopes.sort_by_key(|&id| (id <= last, id));
        }
        scopes.into_iter().find(|id| self.scopes[id].has_runnable())
    }

    pub(super) fn effective_deadline(&self, mut scope: u64, site: Site) -> Result<Option<Instant>> {
        let mut deadline = self.deadline.clone();
        while let Some(group) = self.groups.get(&scope) {
            deadline = earliest(deadline, group.deadline.as_ref(), site)?;
            let Some(owner) = group.owner else { break };
            scope = owner.0;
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
    pub(super) fn wait_until(&self, deadline: &Instant, site: Site) -> Result<()> {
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

    pub(super) fn cleanup_cancelled(&self, id: u64) {
        let runtime = self.runtime();
        let cancelled = {
            let mut state = runtime.scheduler.borrow_mut();
            state.cancel_timers(id);
            state.scopes.get_mut(&id).unwrap().take_cancelled_jobs()
        };
        for (slot, path, job) in cancelled {
            let nested = {
                let mut state = runtime.scheduler.borrow_mut();
                state.receiver_exit(Ticket(id, slot));
                state.groups.iter().find_map(|(&group, spec)| {
                    (spec.owner == Some(Ticket(id, slot))).then_some(group)
                })
            };
            if let Some(nested) = nested {
                runtime
                    .scheduler
                    .borrow_mut()
                    .scopes
                    .get_mut(&nested)
                    .unwrap()
                    .cancel_all();
                if let Err(failure) = self.finish_scope(nested) {
                    runtime
                        .scheduler
                        .borrow_mut()
                        .scopes
                        .get_mut(&id)
                        .unwrap()
                        .cleanup_failed(failure);
                }
            }
            #[cfg(feature = "network")]
            runtime.binding.borrow_mut().close_task_sockets(&path);
            drop(job);
        }
    }

    pub(super) fn finish_scope(&self, id: u64) -> Result<()> {
        self.cleanup_cancelled(id);
        let runtime = self.runtime();
        let mut state = runtime.scheduler.borrow_mut();
        let scope = state.scopes.remove(&id).unwrap();
        state.groups.remove(&id);
        state.channels.retain(|_, channel| channel.scope != id);
        #[cfg(feature = "network")]
        runtime.binding.borrow_mut().close_scope_sockets(id);
        scope.finish()
    }

    pub(in crate::scalar) async fn group(
        &self,
        count: usize,
        limit: Option<&Scalar>,
        rights: &Scalar,
        deadline: Option<&Scalar>,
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
            state.groups.insert(
                id,
                Group {
                    owner,
                    deadline: deadline.cloned(),
                    expired: false,
                },
            );
            (id, owner, path)
        };
        let result = async {
            let mut output = vec![Scalar::Unit; count];
            let mut active = Vec::<(usize, Ticket)>::new();
            let mut next = 0;
            loop {
                self.check()?;
                if runtime.scheduler.borrow().scopes[&id].failed() {
                    return Err(Site::new("task.cancelled")
                        .fail(FailureClass::Diagnostic, "task cancelled"));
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
                                return Err(Site::new("task.cancelled")
                                    .fail(FailureClass::Diagnostic, "task cancelled"));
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
                    self.park(Park::Group(id)).await;
                } else if !self.turn(id, true, deadline, site)?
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
            if failure.site.operation == "task.cancelled" {
                scope.cancel_all();
            } else {
                scope.owner_failed(failure.clone());
            }
        }
        self.finish_scope(id)?;
        result
    }
}

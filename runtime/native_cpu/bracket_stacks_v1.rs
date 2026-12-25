//! `task.bracket` of a packaged program. Its body and its release are functions
//! that run here, on the stack of the task that opened the bracket. A failure
//! ends only the function that it is in, so the release can run after it. The
//! rules are those of the interpreter; see `src/composite/scalars/tasks/brackets.rs`.
//!
//! Only `Form::FlatStop` refers to this, through a table: every program with a
//! bracket has that form, and linkers leave this out of the others. The same
//! table has what the scheduler does about signals.
use super::{
    super::super::{stop, stop_request},
    *,
};
use std::hint::black_box;

/// A bracket whose release has its values, so that nothing can be refused
/// between the body and the release.
pub(super) struct Armed {
    site: usize,
    number: u64,
    captures: Block,
    /// The scopes that the task had open. The others end with the body.
    floor: usize,
    /// Until this is dropped, a signal does not end the process at once.
    held: stop_request::Held,
}

pub(super) struct Hooks {
    pub(super) bracket: fn(Runtime, usize, u64, Block) -> Result<(u64, [u64; 2]), Stop>,
    pub(super) release: fn(Runtime, Armed, Stop) -> Stop,
    pub(super) settle: fn(Runtime),
    pub(super) admit: fn(Runtime, u64, Idle, Option<i64>, usize) -> Result<bool, Stop>,
    pub(super) finish_children: fn(Runtime, u64, usize) -> (Vec<Report>, bool),
    pub(super) finish_group: fn(Runtime, u64, usize) -> (Vec<Report>, bool),
    pub(super) resumed: fn(Runtime) -> Result<(), Stop>,
    pub(super) outcome: fn(Runtime, u64) -> [u64; 4],
    pub(super) stopped: fn(&Tasks) -> bool,
    pub(super) see_stop: fn(Runtime),
    pub(super) begin_wait: fn(Runtime, bool),
}

static HOOKS: AtomicPtr<Hooks> = AtomicPtr::new(ptr::null_mut());

pub(super) fn hooks() -> Option<&'static Hooks> {
    // SAFETY: this is null, or `install` has stored the address of a static.
    unsafe { HOOKS.load(Relaxed).as_ref() }
}

pub(crate) fn install() {
    static TABLE: Hooks = Hooks {
        bracket,
        release: |runtime, armed, stop| {
            runtime.with(|tasks| tasks.enter(armed.site));
            match release(runtime, armed, Err(stop)) {
                Err(stop) => stop,
                Ok(_) => unreachable!("a stopped body has no value"),
            }
        },
        settle: Runtime::settle_cancelled,
        admit: Runtime::admit_releasing,
        finish_children: Runtime::finish_releasing,
        finish_group: Runtime::finish_group,
        resumed: Runtime::resumed,
        outcome: Runtime::ended_body,
        stopped: Tasks::stopped,
        see_stop: Runtime::look_for_stop,
        begin_wait: Runtime::choose_interrupt,
    };
    // See `launcher_stop.rs`.
    HOOKS.store(black_box(&raw const TABLE).cast_mut(), Relaxed);
}

impl Tasks {
    /// Whether the stop that a wait has seen ends the current operation.
    fn stopped(&self) -> bool {
        self.all_cancelled && self.interruptible()
            || self.loops().is_some_and(|loops| (loops.ended)(self))
    }

    /// Whether cancelling the whole program stops the current operation.
    fn interruptible(&self) -> bool {
        self.actor.kept.shield.is_none()
            && (self.ancestors().last())
                .is_none_or(|Ticket(scope, slot)| !self.scopes[&scope].shielded(slot))
    }

    /// Ignore cancellation from outside, and deadlines around the task. Scopes
    /// that it opens from now on still cancel their own children.
    fn raise_shield(&mut self) -> Shield {
        let previous = self.actor.kept.shield.replace(Since::new(self.next_scope));
        self.actor.kept.releases += 1;
        let budget = self.budget.take();
        if previous.is_none() {
            self.actor.suspended = budget;
        }
        Shield(previous, self.actor.kept.intake.take())
    }

    fn lower_shield(&mut self, Shield(previous, intake): Shield) {
        self.actor.kept.shield = previous;
        self.actor.kept.intake = intake;
        self.actor.kept.releases -= 1;
        if previous.is_none() {
            self.budget = self.actor.suspended.take();
        }
        // Tasks that the release started and did not join are ordinary now.
        if let Some(id) = self.owned() {
            let protects = previous.is_some_and(|since| since.is_older(id));
            let releases = self.actor.kept.releases as usize;
            let intake = intake.map(Intake::get);
            self.scope(id).end_release(releases, protects, intake);
        }
    }

    /// Whether the running task releases something while children that it
    /// started before in `scope` can still be cancelled. A release that yields
    /// can also run a scope that its task does not own.
    fn has_older(&self, scope: u64) -> bool {
        self.owned() == Some(scope)
            && self
                .actor
                .kept
                .shield
                .is_some_and(|since| since.is_older(scope))
            && self.scopes[&scope].has_older()
    }

    /// Pick one task below `root` that waits, and make its wait fail.
    fn fail_one_wait(&mut self, root: u64) -> bool {
        let scopes = self.below(root);
        self.stuck = scopes.into_iter().rev().find_map(|id| {
            let slot = self.scope(id).interrupt_wait()?;
            Some(Ticket(id, slot))
        });
        self.stuck.is_some()
    }

    fn enter(&mut self, site: usize) {
        let releasing = false;
        self.actor.kept.brackets.push(Bracket { site, releasing });
    }

    /// Cancel the groups of the jobs that were cancelled. Return the scopes
    /// with jobs to drain.
    fn cancel_groups(&mut self) -> Vec<u64> {
        let mut drained = Vec::new();
        let mut next = self.scopes.first_key_value().map(|(&id, _)| id);
        while let Some(id) = next {
            let group = |job: &Job| job.kept.group.map(|(id, _)| id);
            let scope = self.scope(id);
            let mut groups: Vec<_> = scope.take_unwound().into_iter().filter_map(group).collect();
            if !scope.cancelled_jobs().is_empty() {
                drained.push(id);
                groups.extend(
                    scope
                        .cancelled_jobs()
                        .iter()
                        .filter_map(|job| group(&job.2)),
                );
            }
            for group in groups {
                self.scope(group).cancel_all();
            }
            // A group has a higher number than the scope of its owner.
            next = self.scopes.range(id + 1..).next().map(|(&id, _)| id);
        }
        drained
    }

    /// Whether a task in this group, or in a group below it, is on the call
    /// stack.
    fn running_below(&self, group: u64) -> bool {
        let mut below = vec![group];
        for (&id, inner) in self.groups.range(group + 1..) {
            if inner.owner.is_some_and(|owner| below.contains(&owner.0)) {
                below.push(id);
            }
        }
        below.iter().any(|id| self.scopes[id].has_running())
    }
}

impl Runtime {
    /// Look for a signal that cancels the program or ends its loops.
    fn look_for_stop(self) {
        let stop = stop::interrupt_waits(stop_request::Interrupt::Never);
        self.with(|tasks| {
            tasks.all_cancelled |= matches!(stop, stop_request::Stop::Cancelled(_));
            tasks.stopped |= tasks.all_cancelled;
            if let Some(loops) = tasks.loops() {
                (loops.see_stop)(tasks, stop);
            }
        });
    }

    /// Say which signals end the wait that comes next.
    fn choose_interrupt(self, shared: bool) {
        let loops = self.with(|tasks| tasks.loops());
        let requested = |loops: &loops::Loops| self.with(|tasks| (loops.interrupt)(tasks, shared));
        let interrupt = if loops.is_some_and(requested) {
            stop_request::Interrupt::Requested
        } else if self.with(|tasks| tasks.interruptible()) {
            stop_request::Interrupt::Cancelled
        } else {
            stop_request::Interrupt::Never
        };
        stop::interrupt_waits(interrupt);
    }

    /// See [`Runtime::admit`].
    ///
    /// If the owner of `root` is releasing something, then a cancellation from
    /// outside does not end the wait. It does reach the children that are older
    /// than the release, even while they are parked. If the owner runs an intake
    /// in the release, a request to stop still ends that.
    fn admit_releasing(
        self,
        root: u64,
        idle: Idle,
        until: Option<i64>,
        site: usize,
    ) -> Result<bool, Stop> {
        if !self.with(|tasks| tasks.has_older(root)) {
            return self.admit_due(root, idle, until, site).map(|()| false);
        }
        let (shield, goes_on) = self.with(|tasks| {
            let kept = &mut tasks.actor.kept;
            let goes_on = kept.goes_on;
            kept.goes_on |= kept.intake.is_none();
            (kept.shield.take(), goes_on)
        });
        let result = self.admit_due(root, idle, until, site);
        let cancelled = self.with(|tasks| {
            // The end of an intake alone is no cancellation.
            let intake = tasks.actor.kept.intake.take();
            let cancelled = tasks.running_cancelled();
            tasks.actor.kept.intake = intake;
            tasks.actor.kept.shield = shield;
            tasks.actor.kept.goes_on = goes_on;
            cancelled
        });
        if !matches!(result, Err(Stop::Cancelled)) || !cancelled {
            return result.map(|()| false);
        }
        self.with(|tasks| {
            tasks.scope(root).cancel_older();
            for timer in tasks.scope(root).take_cancelled_timers() {
                tasks.timers.remove(&timer);
            }
        });
        self.settle_cancelled();
        self.with(|tasks| tasks.check_running()).map(|()| true)
    }

    /// See [`Runtime::finish_children`]. Cancelled children may still have to
    /// release what they hold. A request to stop does not end this wait, because
    /// the owner may have an item. It does cancel the children of an intake.
    fn finish_releasing(self, id: u64, site: usize) -> (Vec<Report>, bool) {
        let mut shield = None;
        let goes_on = self.goes_on(true);
        // A cancelled child may wait for a group. Close that group before the
        // next turn, which would run its tasks.
        let mut failures = self.drain(id);
        let mut stopped = self.with(|tasks| tasks.scope(id).failed());
        while self.with(|tasks| tasks.scope(id).unfinished()) {
            let stop = match self.turn(id, Idle::NextTimer, None, site) {
                Ok(true) => None,
                // Only releases are left, and one of them can never go on.
                Ok(false) if stopped && self.with(|tasks| tasks.fail_one_wait(id)) => None,
                Ok(false) => Some(self.check(site, Op::DEADLOCK)),
                Err(stop) => Some(stop),
            };
            self.with(|tasks| match stop {
                None => {}
                Some(Stop::Cancelled) => {
                    // The owner stops, but not before its children.
                    tasks.scope(id).cancel_all();
                    shield.get_or_insert_with(|| tasks.raise_shield());
                }
                Some(Stop::Failed(report)) => {
                    let scope = tasks.scope(id);
                    scope.owner_failed(Fault::Report(report));
                    // Cancelled children get one chance to release what they
                    // hold.
                    if std::mem::replace(&mut stopped, true) {
                        scope.abandon();
                    } else {
                        scope.cancel_all();
                    }
                }
            });
            failures.extend(self.drain(id));
        }
        self.with(|tasks| tasks.actor.kept.goes_on = goes_on);
        let cancelled = shield.is_some();
        if let Some(shield) = shield {
            self.with(|tasks| tasks.lower_shield(shield));
        }
        (failures, cancelled)
    }

    /// End the tasks of a group. Cancelled ones may still have to release what
    /// they hold, and other tasks run meanwhile.
    fn finish_group(self, id: u64, site: usize) -> (Vec<Report>, bool) {
        let mut cancelled = false;
        self.with(|tasks| {
            if tasks.actor.cancelled {
                tasks.scope(id).abandon();
            }
            tasks.groups.get_mut(&id).expect("an open group").closing = true;
        });
        while self.with(|tasks| tasks.scope(id).unfinished()) {
            if self.with(|tasks| tasks.groups[&id].owner.is_some()) {
                self.drain_into(id);
                if self.with(|tasks| tasks.scope(id).unfinished()) {
                    let goes_on = self.goes_on(true);
                    // Only a task that waits for a channel can be stuck.
                    self.suspend(Park::Group(id)).ok();
                    self.with(|tasks| tasks.actor.kept.goes_on = goes_on);
                    cancelled |= self.with(|tasks| tasks.cancelled());
                }
                continue;
            }
            let (failures, stopped) = self.finish_releasing(id, site);
            cancelled |= stopped;
            self.with(|tasks| {
                for failure in failures {
                    tasks.scope(id).cleanup_failed(Fault::Report(failure));
                }
            });
        }
        (self.drain(id), cancelled)
    }

    /// Drain a scope and let it report what failed.
    fn drain_into(self, id: u64) {
        let failures = self.drain(id);
        self.with(|tasks| {
            for failure in failures {
                tasks.scope(id).cleanup_failed(Fault::Report(failure));
            }
        });
    }

    /// A task runs again. That fails if nothing can end the wait of its release.
    fn resumed(self) -> Result<(), Stop> {
        let stuck = self.with(|tasks| {
            let stuck = std::mem::take(&mut tasks.actor.stuck);
            let unwinds = tasks.actor.kept.shield.is_none()
                && (tasks.actor.running)
                    .is_some_and(|Ticket(scope, slot)| tasks.scopes[&scope].cancelled(slot));
            let bracket = tasks.actor.kept.brackets.last();
            bracket
                .map(|bracket| bracket.site)
                .filter(|_| stuck && !unwinds)
        });
        stuck.map_or(Ok(()), |site| Err(self.check(site, Op::DEADLOCK)))
    }

    /// How the body of a bracket ended, and its value or a zero row of the same
    /// schema. Either stays where it is until the release has ended.
    fn ended_body(self, schema: u64) -> [u64; 4] {
        let (how, value) = self.with(|tasks| tasks.outcome);
        let [address, count] = if how == Op::RETURNED {
            value
        } else {
            rows_v1::zero_view(schema)
        };
        [0, how, address, count]
    }

    /// Nothing below a cancelled job may run any more, except to release
    /// something. Settle that before each turn.
    fn settle_cancelled(self) {
        for id in self.with(Tasks::cancel_groups) {
            // Draining a job closes its group, and the scopes in it.
            let ready = self.with(|tasks| {
                let Some(scope) = tasks.scopes.get(&id) else {
                    return false;
                };
                let jobs = scope.cancelled_jobs().iter();
                let mut groups = jobs.filter_map(|job| job.2.kept.group);
                // A task that runs there stops at its next wait.
                !groups.any(|(group, _)| tasks.running_below(group))
            });
            if ready {
                self.drain_into(id);
            }
        }
    }
}

/// Take what a release needs, and at the next call run the body and then that
/// release. Return the value of the body.
fn bracket(
    runtime: Runtime,
    site: usize,
    number: u64,
    captures: Block,
) -> Result<(u64, [u64; 2]), Stop> {
    let Some(armed) = runtime.with(|tasks| tasks.armed.take()) else {
        runtime.with(|tasks| {
            tasks.armed = Some(Armed {
                site,
                number,
                captures,
                floor: tasks.actor.owned.len(),
                held: stop_request::hold(),
            });
        });
        return Ok((0, [0; 2]));
    };
    runtime.with(|tasks| tasks.enter(site));
    let body = runtime.call(number, captures);
    let body = body.map_err(|stop| runtime.unwind(stop, armed.floor));
    let value = release(runtime, armed, body)?;
    Ok((0, ManuallyDrop::new(value).handle()))
}

/// Release what a bracket holds, once its body has ended in this way.
fn release(runtime: Runtime, armed: Armed, body: Result<Block, Stop>) -> Result<Block, Stop> {
    let shield = runtime.with(|tasks| {
        if tasks.actor.cancelled {
            // Its scope was abandoned: nothing may wait any more.
            return None;
        }
        tasks.outcome = match &body {
            Ok(value) => (Op::RETURNED, value.handle()),
            Err(Stop::Failed(_)) => (Op::FAILED, [0; 2]),
            Err(Stop::Cancelled) => (Op::STOPPED, [0; 2]),
        };
        let bracket = tasks.actor.kept.brackets.last_mut();
        bracket.expect("this bracket").releasing = true;
        Some(tasks.raise_shield())
    });
    let released = shield.map(|shield| {
        let released = runtime.call(armed.number, armed.captures);
        let released = released.map_err(|stop| runtime.unwind(stop, armed.floor));
        runtime.with(|tasks| tasks.lower_shield(shield));
        released
    });
    runtime.with(|tasks| tasks.actor.kept.brackets.pop());
    drop(armed.held);
    match (body, released) {
        // The task may have been cancelled during the release, also with the
        // group that it is part of. Say so to the brackets around this one.
        (Ok(value), Some(Ok(_))) => runtime
            .with(|tasks| {
                tasks.cancel_groups();
                tasks.check_cancelled()
            })
            .map(|()| value),
        (body, None | Some(Ok(_))) => body,
        (Err(Stop::Failed(mut failure)), Some(Err(Stop::Failed(release)))) => {
            failure.cleanup.push(release);
            Err(Stop::Failed(failure))
        }
        (_, Some(Err(stop))) => Err(stop),
    }
}

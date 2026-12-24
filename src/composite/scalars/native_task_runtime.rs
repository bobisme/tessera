//! Cooperative scheduling for generated Rust futures. The futures own the
//! continuation; the scheduler only sees stable task paths and wait reasons.
use super::{FailureClass, NativeFailure, Scalar, Site};
use crate::{
    modules::{
        Bindings, Capability, stop,
        stop_request::{Held, StopReason},
    },
    task::{
        Guard, MAX_CHILDREN, OnStop, Path, Scope, Ticket, Wait,
        fifo::{Fifo, Receive, Send},
    },
    time_values::Instant,
};
use std::{
    cell::RefCell,
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    future::{Future, poll_fn},
    num::NonZeroUsize,
    pin::{Pin, pin},
    rc::{Rc, Weak},
    task::{Context as PollContext, Poll, Waker},
};

use brackets::is_cancelled;
use groups::{Group, combine_failures, earliest};

type Result<T> = std::result::Result<T, NativeFailure>;
pub(super) type Body<'a> = Pin<Box<dyn Future<Output = Result<Scalar>> + 'a>>;
type Timer = crate::simulation::Timer;

struct Job<'a> {
    body: Body<'a>,
    rights: BTreeSet<String>,
    next_child: u64,
    /// The group that it waits for.
    group: Option<u64>,
}

enum Park {
    Channel(Wait),
    Yield,
    Sleep(Timer),
    Group(u64),
}

#[derive(Default)]
struct Actor {
    path: Path,
    next_child: u64,
    running: Option<Ticket>,
    owned: Option<u64>,
    park: Option<Park>,
    /// What cancelling the task does while it is parked.
    guard: Guard,
    /// Set while the task releases something: the first scope opened since.
    shield: Option<u64>,
    /// How many releases of the task are running, one inside the other.
    releases: usize,
    /// The time budget of network operations that does not apply meanwhile.
    suspended_deadline: Option<Instant>,
    /// The wait that the task was resumed from can never end.
    stuck: bool,
    /// The intake that the task runs.
    intake: Option<u64>,
    /// A stop does not end the current wait, because the task may have the
    /// result of its intake already.
    goes_on: bool,
    /// What a stop does to the task while it is parked. The innermost loop or
    /// release decides.
    on_stop: Option<OnStop>,
}

/// A deadline operation whose scope owner is running children meanwhile.
struct TimedWait {
    scope: u64,
    /// The child that a timed join cancels at the deadline.
    target: Option<Ticket>,
    deadline: Instant,
    /// The target was cancelled while it waited for children of its own.
    expired: bool,
}

/// How long a scope owner without a runnable child waits for one.
#[derive(Clone, Copy, PartialEq)]
enum Idle {
    Return,
    NextTimer,
    /// Wait until the limit, even when no child has a timer.
    Limit,
}

struct Channel {
    scope: u64,
    receiver: Option<Ticket>,
    fifo: Fifo<Scalar>,
}

#[derive(Default)]
struct Scheduler<'a> {
    actor: Actor,
    active: usize,
    next_scope: u64,
    scopes: BTreeMap<u64, Scope<Job<'a>, Scalar>>,
    /// The task that opened each scope or group.
    parents: BTreeMap<u64, Ticket>,
    next_channel: u64,
    channels: BTreeMap<u64, Channel>,
    /// The time budget of network operations.
    deadline: Option<Instant>,
    /// Deadline operations on the call stack, outermost first.
    timed: Vec<TimedWait>,
    next_timer: Timer,
    timers: BTreeMap<Timer, (u64, Instant)>,
    groups: BTreeMap<u64, Group>,
    last_dispatched: Option<u64>,
    /// Whether the program has brackets or serve loops.
    pairs: bool,
    /// The task whose wait must fail, because nothing can end it.
    stuck: Option<Ticket>,
    /// A wait has seen that the whole program was cancelled.
    stopped: bool,
    /// A wait has seen a request to stop the program.
    stop_requested: Option<StopReason>,
    /// The program itself has asked.
    finishing: Option<Held>,
    /// Running intakes of serve loops, and whether a stop has cancelled each.
    intakes: BTreeMap<u64, bool>,
    next_intake: u64,
    warnings: Vec<String>,
}

struct Runtime<'a, 'p> {
    scheduler: RefCell<Scheduler<'a>>,
    binding: RefCell<&'a mut Bindings<'p>>,
}

// Jobs keep weak references, so dropping a run also drops pending frames.
#[derive(Clone)]
pub(super) struct Context<'a, 'p>(Weak<Runtime<'a, 'p>>);

pub(super) fn run<'a, 'p: 'a, T, F: Future<Output = Result<T>>>(
    binding: &'a mut Bindings<'p>,
    warnings: Vec<String>,
    pairs: bool,
    entry: impl FnOnce(Context<'a, 'p>) -> F,
) -> Result<(T, Vec<String>)> {
    let runtime = Rc::new(Runtime {
        scheduler: RefCell::new(Scheduler {
            warnings,
            pairs,
            ..Scheduler::default()
        }),
        binding: RefCell::new(binding),
    });
    let result = ready(pin!(entry(Context(Rc::downgrade(&runtime)))))?;
    let warnings = std::mem::take(&mut runtime.scheduler.borrow_mut().warnings);
    Ok((result, warnings))
}

fn poll<F: Future + ?Sized>(body: Pin<&mut F>) -> Poll<F::Output> {
    body.poll(&mut PollContext::from_waker(Waker::noop()))
}

fn ready<T>(body: Pin<&mut impl Future<Output = Result<T>>>) -> Result<T> {
    match poll(body) {
        Poll::Ready(result) => result,
        Poll::Pending => Err(Site::new("task.schedule").fail(
            FailureClass::HostAbort,
            "scope owner suspended without driving its children",
        )),
    }
}

fn task_cancelled() -> NativeFailure {
    Site::new("task.cancelled").fail(FailureClass::Diagnostic, "task cancelled")
}

fn deadlock(site: Site) -> NativeFailure {
    site.fail(
        FailureClass::Diagnostic,
        "task scope cannot make progress: no runnable tasks",
    )
}

fn at(site: Site) -> impl Fn(NativeFailure) -> NativeFailure {
    move |failure| failure.at_site(site)
}

fn option(value: Option<Scalar>) -> Scalar {
    Scalar::Option(value.map(Into::into))
}

fn deadline_outcome(value: Scalar, timed_out: bool, tied: bool) -> Scalar {
    Scalar::Record(
        [
            ("value".into(), value),
            ("timedOut".into(), Scalar::Bool(timed_out)),
            ("tied".into(), Scalar::Bool(tied)),
        ]
        .into(),
    )
}

impl Scheduler<'_> {
    fn owned(&self, site: Site) -> Result<u64> {
        self.actor.owned.ok_or_else(|| {
            site.fail(
                FailureClass::Precondition,
                format!(
                    "{} requires a scope owned by the current task",
                    site.operation
                ),
            )
        })
    }

    fn scope(&self) -> Option<u64> {
        self.actor
            .owned
            .or(self.actor.running.map(|ticket| ticket.0))
    }

    /// Whether the current task or a task that waits for it was cancelled.
    fn running_cancelled(&self) -> bool {
        (self.stopped && self.interruptible())
            || self.cancelling_ancestors().any(|Ticket(scope, slot)| {
                self.scopes[&scope].cancelled(slot)
                    || self.groups.get(&scope).is_some_and(|group| group.expired)
            })
    }

    fn cancelled(&self) -> bool {
        self.running_cancelled()
            || self.intake_ended()
            || self
                .actor
                .owned
                .filter(|scope| self.actor.shield.is_none_or(|first| *scope >= first))
                .is_some_and(|scope| self.scopes[&scope].failed())
    }

    fn wake_channels(&mut self, scope: u64) {
        let channels = &self.channels;
        self.scopes.get_mut(&scope).unwrap().wake(|wait| {
            let fifo = &channels[&wait.channel].fifo;
            if wait.send {
                fifo.send_ready()
            } else {
                fifo.receive_ready()
            }
        });
    }

    fn receiver_exit(&mut self, ticket: Ticket) {
        let stopped = self.is_stopped(Some(ticket));
        for channel in self
            .channels
            .values_mut()
            .filter(|c| c.receiver == Some(ticket))
        {
            channel.fifo.closing(stopped);
            drop(channel.fifo.close_receive());
        }
        self.wake_channels(ticket.0);
    }

    fn cancel_timers(&mut self, scope: u64) {
        for timer in self.scopes.get_mut(&scope).unwrap().take_cancelled_timers() {
            self.timers.remove(&timer);
        }
    }
}

impl<'a, 'p: 'a> Context<'a, 'p> {
    fn runtime(&self) -> Rc<Runtime<'a, 'p>> {
        self.0.upgrade().expect("active native run")
    }

    pub(super) fn with_binding<T>(&self, call: impl FnOnce(&mut Bindings<'p>) -> T) -> T {
        call(&mut self.runtime().binding.borrow_mut())
    }

    pub(super) fn warn(&self, warning: String) {
        self.runtime().scheduler.borrow_mut().warnings.push(warning);
    }

    pub(super) fn check(&self) -> Result<()> {
        if self.runtime().scheduler.borrow().cancelled() {
            return Err(task_cancelled());
        }
        Ok(())
    }

    pub(super) fn scope(
        &self,
        site: Site,
        body: impl Future<Output = Result<Scalar>>,
    ) -> Result<Scalar> {
        let runtime = self.runtime();
        let (id, previous) = {
            let mut state = runtime.scheduler.borrow_mut();
            if state.active >= 64 {
                return Err(site.fail(
                    FailureClass::ResourceLimit,
                    "task scopes and yields permit at most 64 active task frames",
                ));
            }
            state.active += 1;
            let id = state.next_scope;
            state.next_scope += 1;
            let previous = state.actor.owned.replace(id);
            let path = state.actor.path.clone();
            state.scopes.insert(id, Scope::new(id, path));
            state.record_scope(id);
            (id, previous)
        };
        let mut result = ready(pin!(body));
        if let Err(failure) = &result {
            let mut state = runtime.scheduler.borrow_mut();
            let scope = state.scopes.get_mut(&id).unwrap();
            if !is_cancelled(failure) {
                scope.owner_failed(failure.clone());
            }
            // If the scope had failed before, a release function may have
            // started more children since.
            scope.cancel_all();
        }
        // Leaving is a wait, and can be cancelled, only while children remain.
        let (cleanup, cancelled) = self.finish_children(id, site);
        if cancelled {
            result = Err(task_cancelled());
        }
        {
            let mut state = runtime.scheduler.borrow_mut();
            state.actor.owned = previous;
            state.active -= 1;
        }
        self.finish_scope(id, cleanup)?;
        result
    }

    pub(super) fn spawn(
        &self,
        rights: &Scalar,
        receiver_values: &[&Scalar],
        site: Site,
        body: impl Future<Output = Result<Scalar>> + 'a,
    ) -> Result<Scalar> {
        let runtime = self.runtime();
        let id = runtime.scheduler.borrow().owned(site)?;
        let ceiling = self.delegate(rights, site)?;
        let mut state = runtime.scheduler.borrow_mut();
        let receivers = receiver_values
            .iter()
            .filter_map(|value| match value {
                Scalar::Receiver(id) => Some(*id),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        for receiver in &receivers {
            if !state
                .channels
                .get(receiver)
                .is_some_and(|channel| channel.scope == id && channel.receiver.is_none())
            {
                return Err(site.fail(
                    FailureClass::Precondition,
                    "channel receiver already has an owner or belongs to a different scope",
                ));
            }
        }
        let ticket = state.start_child(id, ceiling, Box::pin(body), site)?;
        for receiver in receivers {
            state.channels.get_mut(&receiver).unwrap().receiver = Some(ticket);
        }
        Ok(Scalar::Task(ticket.0, ticket.1))
    }

    fn delegate(&self, rights: &Scalar, site: Site) -> Result<BTreeSet<String>> {
        let runtime = self.runtime();
        let Scalar::Seq(rights) = rights else {
            unreachable!()
        };
        let binding = runtime.binding.borrow();
        let mut ceiling = BTreeSet::new();
        for right in rights.iter() {
            let Scalar::String(right) = right else {
                unreachable!()
            };
            if !Capability::named(right) {
                return Err(site.fail(
                    FailureClass::Precondition,
                    format!("unknown task capability '{right}'"),
                ));
            }
            if binding
                .task_rights
                .as_ref()
                .is_none_or(|parent| parent.contains(right.as_ref()))
            {
                ceiling.insert(right.to_string());
            }
        }
        Ok(ceiling)
    }

    fn ticket(value: &Scalar) -> Ticket {
        let Scalar::Task(id, slot) = *value else {
            unreachable!()
        };
        Ticket(id, slot)
    }

    pub(super) fn join(&self, value: &Scalar, site: Site) -> Result<Scalar> {
        let ticket = Self::ticket(value);
        let runtime = self.runtime();
        let (id, path) = {
            let state = runtime.scheduler.borrow();
            (state.owned(site)?, state.actor.path.clone())
        };
        loop {
            let joined = runtime
                .scheduler
                .borrow_mut()
                .scopes
                .get_mut(&id)
                .unwrap()
                .join(&path, ticket)
                .map_err(|failure| failure.at_site(site))?;
            if let Some(value) = joined {
                if value.is_none() {
                    runtime.scheduler.borrow_mut().end_join(ticket)?;
                }
                return Ok(option(value));
            }
            if !self.turn(id, Idle::NextTimer, None, site)? {
                return Err(deadlock(site));
            }
            self.check()?;
        }
    }

    pub(super) fn cancel(&self, value: &Scalar, site: Site) -> Result<Scalar> {
        let runtime = self.runtime();
        let mut state = runtime.scheduler.borrow_mut();
        let id = state.owned(site)?;
        let path = state.actor.path.clone();
        let ticket = Self::ticket(value);
        state
            .scopes
            .get_mut(&id)
            .unwrap()
            .cancel(&path, ticket)
            .map_err(|failure| failure.at_site(site))?;
        drop(state);
        combine_failures(self.drain_cancelled(id)).map_or(Ok(Scalar::Unit), Err)
    }

    pub(super) async fn yield_now(&self, site: Site) -> Result<Scalar> {
        let runtime = self.runtime();
        self.check()?;
        let (scope, park) = {
            let state = runtime.scheduler.borrow();
            if state.active >= 64 {
                return Err(site.fail(
                    FailureClass::ResourceLimit,
                    "task scopes and yields permit at most 64 active task frames",
                ));
            }
            (
                state.scope(),
                state.actor.owned.is_none()
                    && state.actor.running.is_some()
                    && state.scope().is_some_and(|id| {
                        // A serve loop yields each time. If it ran its siblings
                        // on top of itself, one that never waits would never
                        // return to it.
                        state.actor.intake.is_some()
                            || state.timed.iter().any(|wait| wait.scope == id)
                            || state.groups.contains_key(&id)
                    }),
            )
        };
        if park {
            self.park(Park::Yield).await?;
        } else if let Some(id) = scope {
            self.turn(id, Idle::Return, None, site)?;
            runtime.scheduler.borrow_mut().end_yield();
        } else {
            self.notice_stop()?;
        }
        self.check()?;
        Ok(Scalar::Unit)
    }

    async fn park(&self, reason: Park) -> Result<()> {
        let mut reason = Some(reason);
        poll_fn(|_| match reason.take() {
            Some(reason) => {
                self.runtime().scheduler.borrow_mut().actor.park = Some(reason);
                Poll::Pending
            }
            None => Poll::Ready(()),
        })
        .await;
        let runtime = self.runtime();
        let mut state = runtime.scheduler.borrow_mut();
        let stuck = std::mem::take(&mut state.actor.stuck);
        let unwinds = state.actor.shield.is_none()
            && state
                .actor
                .running
                .is_some_and(|Ticket(scope, slot)| state.scopes[&scope].cancelled(slot));
        if stuck && !unwinds {
            return Err(deadlock(Site::new("bracket")));
        }
        Ok(())
    }

    fn turn(&self, root: u64, idle: Idle, until: Option<&Instant>, site: Site) -> Result<bool> {
        let runtime = self.runtime();
        if runtime.scheduler.borrow().pairs {
            self.settle_cancelled();
        }
        if self.admit_timers(root, idle, until, site)? {
            return Ok(true);
        }
        let (id, slot, path, mut job, actor, previous_deadline) = {
            let mut state = runtime.scheduler.borrow_mut();
            let scopes = state.dispatch_scopes(root);
            #[cfg(tessera_simulation)]
            let (id, slot) = {
                let mut ready = scopes
                    .iter()
                    .flat_map(|&scope| {
                        state.scopes[&scope]
                            .runnable()
                            .into_iter()
                            .map(move |(path, slot)| (path, scope, slot))
                    })
                    .collect::<Vec<_>>();
                if ready.is_empty() {
                    return Ok(false);
                }
                ready.sort_unstable();
                let paths = ready
                    .iter()
                    .map(|(path, _, _)| path.ordinals())
                    .collect::<Vec<_>>();
                let selected = runtime
                    .binding
                    .borrow_mut()
                    .provider
                    .choose_task(&paths)
                    .map_err(|failure| failure.at_site(site))?;
                let (_, id, slot) = &ready[selected];
                (*id, *slot)
            };
            #[cfg(not(tessera_simulation))]
            let Some(id) = state.select_scope(scopes) else {
                return Ok(false);
            };
            let scope = state.scopes.get_mut(&id).unwrap();
            #[cfg(tessera_simulation)]
            let (slot, path, job) = scope.take_runnable(slot);
            #[cfg(not(tessera_simulation))]
            let (slot, path, job) = scope.next().expect("ready scope");
            let deadline = match state.effective_deadline(root, Ticket(id, slot), site) {
                Ok(deadline) => deadline,
                Err(failure) => {
                    let scope = state.scopes.get_mut(&id).unwrap();
                    scope.yield_ready(slot, job);
                    return Err(failure);
                }
            };
            let previous_deadline = std::mem::replace(&mut state.deadline, deadline);
            state.last_dispatched = Some(id);
            let stuck = state.stuck.take_if(|stuck| *stuck == Ticket(id, slot));
            let actor = std::mem::replace(
                &mut state.actor,
                Actor {
                    path: path.clone(),
                    running: Some(Ticket(id, slot)),
                    next_child: job.next_child,
                    stuck: stuck.is_some(),
                    ..Actor::default()
                },
            );
            state.active += 1;
            (id, slot, path, job, actor, previous_deadline)
        };
        let ceiling = {
            let mut binding = runtime.binding.borrow_mut();
            #[cfg(tessera_simulation)]
            binding.provider.set_task_path(path.ordinals());
            binding.task_rights.replace(std::mem::take(&mut job.rights))
        };
        let outcome = poll(job.body.as_mut());
        {
            let mut binding = runtime.binding.borrow_mut();
            #[cfg(tessera_simulation)]
            binding.provider.set_task_path(actor.path.ordinals());
            job.rights = std::mem::replace(&mut binding.task_rights, ceiling).unwrap();
        }
        let mut state = runtime.scheduler.borrow_mut();
        state.active -= 1;
        state.deadline = previous_deadline;
        let exited = std::mem::replace(&mut state.actor, actor);
        job.next_child = exited.next_child;
        match outcome {
            Poll::Pending => {
                let park = exited
                    .park
                    .expect("generated suspension declares a wait reason");
                let mut guard = exited.guard;
                job.group = None;
                if let Park::Group(group) = park {
                    job.group = Some(group);
                    // The children of a group may have something to release.
                    if guard == Guard::None && state.groups[&group].brackets {
                        guard = Guard::Open;
                    }
                }
                let scope = state.scopes.get_mut(&id).unwrap();
                scope.guard(slot, guard, exited.on_stop.unwrap_or_default());
                match park {
                    Park::Channel(wait) => scope.park(slot, job, wait),
                    Park::Yield => scope.yield_ready(slot, job),
                    Park::Sleep(timer) => scope.sleep(slot, job, timer),
                    Park::Group(group) => scope.park_group(slot, job, group),
                }
            }
            Poll::Ready(result) => {
                #[cfg(feature = "network")]
                runtime.binding.borrow_mut().close_task_sockets(&path);
                state.receiver_exit(Ticket(id, slot));
                let outcome = match result {
                    Err(failure) if is_cancelled(&failure) => Ok(None),
                    other => other.map(Some),
                };
                state.scopes.get_mut(&id).unwrap().complete(slot, outcome);
                state.signal_group(id);
                drop(state);
                self.drop_cancelled_into(id);
            }
        }
        Ok(true)
    }

    /// Make the children of `scope` runnable whose timers are due. Without a
    /// runnable child, wait as `idle` says, but not past `until`. A task on
    /// the call stack is cancelled here when its own deadline passes: a timed
    /// join at the next wait, a group at once.
    ///
    /// If the owner of `scope` is releasing something, then a cancellation
    /// from outside does not end the wait. It does reach the children that
    /// are older than the release, even while they are parked. Return whether
    /// it did, because a join may then have its answer. If the owner runs an
    /// intake in the release, a stop still ends that.
    fn admit_timers(
        &self,
        scope: u64,
        idle: Idle,
        until: Option<&Instant>,
        site: Site,
    ) -> Result<bool> {
        let runtime = self.runtime();
        if !runtime.scheduler.borrow().has_older_children(scope) {
            return self.admit_due(scope, idle, until, site).map(|()| false);
        }
        let (shield, goes_on) = {
            let actor = &mut runtime.scheduler.borrow_mut().actor;
            let goes_on = actor.goes_on;
            actor.goes_on |= actor.intake.is_none();
            (actor.shield.take(), goes_on)
        };
        let result = self.admit_due(scope, idle, until, site);
        let mut state = runtime.scheduler.borrow_mut();
        let cancelled = state.running_cancelled();
        state.actor.goes_on = goes_on;
        state.actor.shield = shield;
        if !result.as_ref().is_err_and(is_cancelled) || !cancelled {
            return result.map(|()| false);
        }
        state.scopes.get_mut(&scope).unwrap().cancel_older();
        state.cancel_timers(scope);
        drop(state);
        self.settle_cancelled();
        let state = runtime.scheduler.borrow();
        state.check_running().map(|()| true)
    }

    fn admit_due(&self, scope: u64, idle: Idle, until: Option<&Instant>, site: Site) -> Result<()> {
        let runtime = self.runtime();
        self.notice_stop()?;
        let join = runtime.scheduler.borrow().enclosing_join(until, site)?;
        if let Some((index, deadline)) = &join
            && self.task_clock(site)?.reached(deadline).map_err(at(site))?
        {
            return Err(runtime.scheduler.borrow_mut().expire_join(*index));
        }
        let limit = join.as_ref().map(|(_, deadline)| deadline).or(until);
        loop {
            let (waits, pending) = {
                let state = runtime.scheduler.borrow();
                let timed = |id| state.groups.get(id).is_some_and(Group::timed);
                let waits = state
                    .dispatch_scopes(scope)
                    .iter()
                    .any(|id| state.scopes[id].sleeping() || timed(id));
                let pending = !state.timers.is_empty() || state.groups.values().any(Group::timed);
                (waits, pending)
            };
            if !pending && idle != Idle::Limit {
                return Ok(());
            }
            let now = self.task_clock(site)?;
            let mut state = runtime.scheduler.borrow_mut();
            let next = state.wake_due(&now, limit, site)?;
            state.check_running()?;
            let scopes = state.dispatch_scopes(scope);
            if idle == Idle::Return
                || (idle == Idle::NextTimer && !waits)
                || scopes.is_empty()
                || state.select_scope(scopes).is_some()
            {
                return Ok(());
            }
            let Some(next) = next else { return Ok(()) };
            if now.reached(&next).map_err(at(site))? {
                return match &join {
                    Some((index, _)) => Err(state.expire_join(*index)),
                    None => Ok(()),
                };
            }
            drop(state);
            let requested = self.stop_requested();
            match self.interruptible(true, || self.wait_until(&next, site), |_| false) {
                // The wait may have ended early for the serve loops of other
                // tasks, so nothing else follows from its end.
                Ok(_) if !requested && self.stop_requested() => {}
                Ok(waited) => waited?,
                Err(stopped) => {
                    // As in the interpreter, tasks whose timers are due by
                    // now come first when the program is cancelled.
                    let now = self.task_clock(site)?;
                    let mut state = runtime.scheduler.borrow_mut();
                    state.wake_due(&now, limit, site)?;
                    return Err(stopped);
                }
            }
        }
    }

    fn task_clock(&self, site: Site) -> Result<Instant> {
        self.with_binding(|binding| binding.provider.monotonic_now())
            .map_err(at(site))
    }

    pub(super) async fn sleep(&self, value: &Scalar, site: Site) -> Result<Scalar> {
        use crate::time_values::sleep_duration;
        let runtime = self.runtime();
        let (running, owned) = {
            let state = runtime.scheduler.borrow();
            (state.actor.running, state.actor.owned)
        };
        self.with_binding(|binding| binding.allow_clock(Capability::Timer, site))?;
        if running.is_none()
            && owned.is_none()
            && let Scalar::Duration(delay) = value
        {
            let sleep = || self.with_binding(|binding| binding.provider.sleep(*delay));
            self.interruptible(false, sleep, |_| false)?
                .map_err(at(site))?;
            return Ok(Scalar::Unit);
        }
        let deadline = {
            let mut binding = runtime.binding.borrow_mut();
            match value {
                Scalar::Instant(deadline) => deadline.clone(),
                Scalar::Duration(delay) => {
                    sleep_duration(*delay).map_err(at(site))?;
                    binding
                        .provider
                        .monotonic_now()
                        .and_then(|now| now.checked_add(*delay))
                        .map_err(at(site))?
                }
                _ => unreachable!(),
            }
        };
        if let Some(scope) = owned {
            // The owner stays on the stack and runs its children meanwhile.
            let until = Some(&deadline);
            loop {
                // A child can work past the end of this wait.
                self.admit_timers(scope, Idle::Return, until, site)?;
                if self
                    .task_clock(site)?
                    .reached(&deadline)
                    .map_err(at(site))?
                {
                    break;
                }
                if self.turn(scope, Idle::Return, until, site)? {
                    self.check()?;
                } else {
                    self.admit_timers(scope, Idle::Limit, until, site)?;
                }
            }
        } else if let Some(Ticket(scope, _)) = running {
            let timer = {
                let mut state = runtime.scheduler.borrow_mut();
                let timer = state.next_timer;
                state.next_timer += 1;
                state.timers.insert(timer, (scope, deadline));
                timer
            };
            self.park(Park::Sleep(timer)).await?;
        } else {
            let sleep = || self.with_binding(|binding| binding.provider.sleep_until(&deadline));
            self.interruptible(false, sleep, |_| false)?
                .map_err(at(site))?;
        }
        self.check()?;
        Ok(Scalar::Unit)
    }

    pub(super) fn channel(&self, value: &Scalar, site: Site) -> Result<Scalar> {
        let runtime = self.runtime();
        let mut state = runtime.scheduler.borrow_mut();
        let scope = state.owned(site)?;
        let Scalar::Int(capacity) = *value else {
            unreachable!()
        };
        let capacity = usize::try_from(capacity)
            .ok()
            .and_then(NonZeroUsize::new)
            .filter(|n| n.get() <= 4096)
            .ok_or_else(|| {
                site.fail(
                    FailureClass::Precondition,
                    "channel capacity must be in 1..4096",
                )
            })?;
        if state.channels.len() >= 256 {
            return Err(site.fail(
                FailureClass::ResourceLimit,
                "at most 256 channels may be open in this run",
            ));
        }
        let id = state.next_channel;
        state.next_channel += 1;
        state.channels.insert(
            id,
            Channel {
                scope,
                receiver: None,
                fifo: Fifo::new(capacity),
            },
        );
        Ok(Scalar::Record(
            [
                ("sender".into(), Scalar::Sender(id)),
                ("receiver".into(), Scalar::Receiver(id)),
            ]
            .into(),
        ))
    }

    fn channel_id(value: &Scalar) -> u64 {
        let (Scalar::Sender(id) | Scalar::Receiver(id)) = *value else {
            unreachable!()
        };
        id
    }

    fn channel_scope(&self, id: u64, site: Site) -> Result<u64> {
        let runtime = self.runtime();
        let state = runtime.scheduler.borrow();
        state
            .scope()
            .filter(|scope| {
                state
                    .channels
                    .get(&id)
                    .is_some_and(|channel| channel.scope == *scope)
            })
            .ok_or_else(|| {
                site.fail(
                    FailureClass::Precondition,
                    "channel endpoint belongs to a different task scope",
                )
            })
    }

    pub(super) async fn exchange(
        &self,
        endpoint: &Scalar,
        mut message: Option<Scalar>,
        site: Site,
    ) -> Result<Scalar> {
        let channel = Self::channel_id(endpoint);
        let scope = self.channel_scope(channel, site)?;
        let runtime = self.runtime();
        let wait = Wait {
            channel,
            send: message.is_some(),
        };
        let mut waited = false;
        loop {
            let owner = {
                let mut state = runtime.scheduler.borrow_mut();
                let caller = state.actor.running.filter(|ticket| ticket.0 == scope);
                let fifo = state.channels.get_mut(&channel).unwrap();
                if !wait.send {
                    if fifo.receiver.is_some() && fifo.receiver != caller {
                        return Err(site.fail(
                            FailureClass::Precondition,
                            "channel receiver belongs to another task",
                        ));
                    }
                    fifo.receiver = caller;
                }
                let result = if let Some(value) = message.take() {
                    match fifo.fifo.send(value) {
                        Send::Committed => Some(Scalar::ok(Scalar::Unit)),
                        Send::Closed(value) => Some(Scalar::Result(Err(value.into()))),
                        Send::Full(value) => {
                            // The parked future owns the uncommitted message.
                            // Cancellation drops it; the FIFO has no copy.
                            message = Some(value);
                            None
                        }
                    }
                } else {
                    match fifo.fifo.receive() {
                        Receive::Value(value) => Some(option(Some(value))),
                        Receive::End => Some(option(None)),
                        Receive::Empty => None,
                    }
                };
                let fifo = &fifo.fifo;
                let (closed_by_stop, was_full) = (fifo.closed_by_stop(), fifo.was_full());
                if let Some(result) = result {
                    state.wake_channels(scope);
                    let empty = match &result {
                        // Without the stop, it would wait now.
                        Scalar::Option(None) => true,
                        Scalar::Result(Err(_)) => waited || was_full,
                        _ => false,
                    };
                    state.end_empty_wait(empty && closed_by_stop)?;
                    return Ok(result);
                }
                state.actor.owned.is_some()
            };
            if owner {
                if !self.turn(scope, Idle::NextTimer, None, site)? {
                    return Err(deadlock(site));
                }
            } else {
                self.park(Park::Channel(wait)).await?;
            }
            self.check()?;
            waited = true;
        }
    }

    pub(super) fn close_channel(
        &self,
        endpoint: &Scalar,
        send: bool,
        site: Site,
    ) -> Result<Scalar> {
        let id = Self::channel_id(endpoint);
        let scope = self.channel_scope(id, site)?;
        let runtime = self.runtime();
        let mut state = runtime.scheduler.borrow_mut();
        let stopped = state.is_stopped(state.actor.running);
        let fifo = &mut state.channels.get_mut(&id).unwrap().fifo;
        fifo.closing(stopped);
        if send {
            fifo.close_send();
        } else {
            drop(fifo.close_receive());
        }
        state.wake_channels(scope);
        Ok(Scalar::Unit)
    }

    fn sample(&self, deadline: &Instant, site: Site) -> Result<Ordering> {
        self.with_binding(|binding| {
            binding.allow_clock(Capability::Timer, site)?;
            binding.allow_clock(Capability::MonotonicClock, site)?;
            let now = binding
                .provider
                .monotonic_now()
                .map_err(|failure| failure.at_site(site))?;
            if !now
                .reached(deadline)
                .map_err(|failure| failure.at_site(site))?
            {
                Ok(Ordering::Less)
            } else if now == *deadline {
                Ok(Ordering::Equal)
            } else {
                Ok(Ordering::Greater)
            }
        })
    }

    pub(super) fn deadline(
        &self,
        target: &Scalar,
        deadline: &Scalar,
        drain: bool,
        site: Site,
    ) -> Result<Scalar> {
        let Scalar::Instant(deadline) = deadline else {
            unreachable!()
        };
        let runtime = self.runtime();
        let (scope, path) = {
            let state = runtime.scheduler.borrow();
            (state.owned(site)?, state.actor.path.clone())
        };
        let channel = if let Scalar::Receiver(channel) = *target {
            if !runtime
                .scheduler
                .borrow()
                .channels
                .get(&channel)
                .is_some_and(|channel| channel.scope == scope && channel.receiver.is_none())
            {
                return Err(site.fail(
                    FailureClass::Precondition,
                    "deadline operation requires the scope's own receiver",
                ));
            }
            Some(channel)
        } else {
            None
        };
        let mut time = self.sample(deadline, site)?;
        if drain {
            self.close_channel(target, true, site)?;
            let id = channel.unwrap();
            let mut values = Vec::new();
            while time.is_lt() && runtime.scheduler.borrow().channels[&id].fifo.pending() {
                let Scalar::Option(Some(value)) = ready(pin!(self.exchange(target, None, site)))?
                else {
                    unreachable!()
                };
                values.push(value.as_ref().clone());
                time = self.sample(deadline, site)?;
            }
            let timed_out = runtime.scheduler.borrow().channels[&id].fifo.pending();
            self.close_channel(target, false, site)?;
            return Ok(deadline_outcome(
                Scalar::Seq(values.into()),
                timed_out,
                timed_out && time.is_eq(),
            ));
        }
        let mut expired = false;
        loop {
            let available = if let Some(id) = channel {
                runtime.scheduler.borrow().channels[&id]
                    .fifo
                    .receive_ready()
            } else {
                runtime
                    .scheduler
                    .borrow_mut()
                    .scopes
                    .get_mut(&scope)
                    .unwrap()
                    .join_ready(&path, Self::ticket(target))
                    .map_err(|failure| failure.at_site(site))?
            };
            if available || !time.is_lt() {
                let winner = available && !expired && !time.is_gt();
                let value = if channel.is_none() {
                    // An expired child looks finished, but was not dropped.
                    let stopped = if available && !expired {
                        Ok(Scalar::Unit)
                    } else {
                        self.cancel(target, site)
                    };
                    let value = runtime
                        .scheduler
                        .borrow_mut()
                        .scopes
                        .get_mut(&scope)
                        .unwrap()
                        .settle(&path, Self::ticket(target))
                        .map_err(at(site))?;
                    stopped?;
                    if value.is_none() && !expired {
                        let ticket = Self::ticket(target);
                        runtime.scheduler.borrow_mut().end_join(ticket)?;
                    }
                    option(value.filter(|_| winner))
                } else if winner {
                    ready(pin!(self.exchange(target, None, site)))?
                } else {
                    option(None)
                };
                return Ok(deadline_outcome(value, !winner, winner && time.is_eq()));
            }
            let prior = {
                let mut state = runtime.scheduler.borrow_mut();
                state.timed.push(TimedWait {
                    scope,
                    target: channel.is_none().then(|| Self::ticket(target)),
                    deadline: deadline.clone(),
                    expired: false,
                });
                let budget = earliest(state.deadline.clone(), Some(deadline), site)?;
                std::mem::replace(&mut state.deadline, budget)
            };
            let ran = self.turn(scope, Idle::Limit, Some(deadline), site);
            {
                let mut state = runtime.scheduler.borrow_mut();
                state.deadline = prior;
                expired |= state.timed.pop().expect("this wait").expired;
            }
            let ran = ran?;
            self.check()?;
            time = self.sample(deadline, site)?;
            if !ran && time.is_lt() {
                return Err(site.fail(
                    FailureClass::HostAbort,
                    "timer returned before the deadline",
                ));
            }
        }
    }

    /// A network operation that waits to receive something.
    #[cfg(feature = "network")]
    pub(super) fn network_wait<T>(
        &self,
        capability: Capability,
        site: Site,
        operation: impl FnOnce(
            &mut crate::modules::network_state::NetworkState<'_>,
        ) -> std::result::Result<T, crate::modules::IoError>,
    ) -> Result<std::result::Result<T, crate::modules::IoError>> {
        self.interruptible(
            false,
            || self.network(capability, site, operation),
            |result| matches!(result, Ok(Ok(_))),
        )?
    }

    #[cfg(feature = "network")]
    pub(super) fn network<T>(
        &self,
        capability: Capability,
        site: Site,
        operation: impl FnOnce(
            &mut crate::modules::network_state::NetworkState<'_>,
        ) -> std::result::Result<T, crate::modules::IoError>,
    ) -> Result<std::result::Result<T, crate::modules::IoError>> {
        let runtime = self.runtime();
        let (owner, deadline) = {
            let state = runtime.scheduler.borrow();
            (
                crate::modules::network::SocketOwner {
                    path: state.actor.path.clone(),
                    scope: state.scope(),
                },
                state.deadline.clone(),
            )
        };
        let result = runtime
            .binding
            .borrow_mut()
            .network_call(capability, owner, deadline, site, operation);
        result
    }
}

//! Cooperative scheduling for generated Rust futures. The futures own the
//! continuation; the scheduler only sees stable task paths and wait reasons.
use super::{FailureClass, NativeFailure, Scalar, Site};
use crate::{
    modules::{Bindings, Capability},
    task::{
        MAX_CHILDREN, Path, Scope, Ticket, Wait,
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

use groups::{Group, earliest};

type Result<T> = std::result::Result<T, NativeFailure>;
pub(super) type Body<'a> = Pin<Box<dyn Future<Output = Result<Scalar>> + 'a>>;
type Timer = crate::simulation::Timer;

struct Job<'a> {
    body: Body<'a>,
    rights: BTreeSet<String>,
    next_child: u64,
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
    next_channel: u64,
    channels: BTreeMap<u64, Channel>,
    deadline: Option<Instant>,
    next_timer: Timer,
    timers: BTreeMap<Timer, (u64, Instant)>,
    groups: BTreeMap<u64, Group>,
    last_dispatched: Option<u64>,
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
    entry: impl FnOnce(Context<'a, 'p>) -> F,
) -> Result<(T, Vec<String>)> {
    let runtime = Rc::new(Runtime {
        scheduler: RefCell::new(Scheduler {
            warnings,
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

fn deadlock(site: Site) -> NativeFailure {
    site.fail(
        FailureClass::Diagnostic,
        "task scope cannot make progress: no runnable tasks",
    )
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

    fn cancelled(&self) -> bool {
        self.actor
            .running
            .is_some_and(|Ticket(scope, slot)| self.scopes[&scope].cancelled(slot))
            || self
                .actor
                .owned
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
        for channel in self
            .channels
            .values_mut()
            .filter(|c| c.receiver == Some(ticket))
        {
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
            return Err(
                Site::new("task.cancelled").fail(FailureClass::Diagnostic, "task cancelled")
            );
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
            (id, previous)
        };
        let result = ready(pin!(body));
        if let Err(failure) = &result {
            let mut state = runtime.scheduler.borrow_mut();
            let scope = state.scopes.get_mut(&id).unwrap();
            if failure.site.operation == "task.cancelled" {
                scope.cancel_all();
            } else {
                scope.owner_failed(failure.clone());
            }
        }
        loop {
            match self.turn(id, true, None, site) {
                Ok(true) => continue,
                Ok(false) => break,
                Err(failure) => {
                    runtime
                        .scheduler
                        .borrow_mut()
                        .scopes
                        .get_mut(&id)
                        .unwrap()
                        .owner_failed(failure);
                    break;
                }
            }
        }
        {
            let mut state = runtime.scheduler.borrow_mut();
            if state.scopes[&id].waiting() {
                state
                    .scopes
                    .get_mut(&id)
                    .unwrap()
                    .owner_failed(deadlock(site));
            }
            state.actor.owned = previous;
            state.active -= 1;
        }
        self.finish_scope(id)?;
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
                return Ok(option(value));
            }
            if !self.turn(id, true, None, site)? {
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
        self.cleanup_cancelled(id);
        Ok(Scalar::Unit)
    }

    pub(super) async fn yield_now(&self, site: Site) -> Result<Scalar> {
        let runtime = self.runtime();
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
                    && (state.deadline.is_some()
                        || state
                            .scope()
                            .is_some_and(|id| state.groups.contains_key(&id))),
            )
        };
        if park {
            self.park(Park::Yield).await;
        } else if let Some(id) = scope {
            self.turn(id, false, None, site)?;
        }
        self.check()?;
        Ok(Scalar::Unit)
    }

    async fn park(&self, reason: Park) {
        let mut reason = Some(reason);
        poll_fn(|_| match reason.take() {
            Some(reason) => {
                self.runtime().scheduler.borrow_mut().actor.park = Some(reason);
                Poll::Pending
            }
            None => Poll::Ready(()),
        })
        .await
    }

    fn turn(&self, root: u64, advance: bool, until: Option<&Instant>, site: Site) -> Result<bool> {
        self.admit_timers(root, advance, until, site)?;
        let runtime = self.runtime();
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
            let deadline = state.effective_deadline(id, site)?;
            let previous_deadline = std::mem::replace(&mut state.deadline, deadline);
            let scope = state.scopes.get_mut(&id).unwrap();
            #[cfg(tessera_simulation)]
            let (slot, path, job) = scope.take_runnable(slot);
            #[cfg(not(tessera_simulation))]
            let (slot, path, job) = scope.next().expect("ready scope");
            state.last_dispatched = Some(id);
            let actor = std::mem::replace(
                &mut state.actor,
                Actor {
                    path: path.clone(),
                    running: Some(Ticket(id, slot)),
                    next_child: job.next_child,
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
                let scope = state.scopes.get_mut(&id).unwrap();
                match exited
                    .park
                    .expect("generated suspension declares a wait reason")
                {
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
                    Err(failure) if failure.site.operation == "task.cancelled" => Ok(None),
                    other => other.map(Some),
                };
                state.scopes.get_mut(&id).unwrap().complete(slot, outcome);
                state.signal_group(id);
                drop(state);
                self.cleanup_cancelled(id);
            }
        }
        Ok(true)
    }

    fn admit_timers(
        &self,
        scope: u64,
        advance: bool,
        until: Option<&Instant>,
        site: Site,
    ) -> Result<()> {
        let runtime = self.runtime();
        let until = earliest(runtime.scheduler.borrow().deadline.clone(), until, site)?;
        loop {
            let scopes = runtime.scheduler.borrow().dispatch_scopes(scope);
            let clocks_needed = {
                let state = runtime.scheduler.borrow();
                scopes.iter().any(|id| {
                    state.scopes[id].sleeping()
                        || state
                            .groups
                            .get(id)
                            .is_some_and(|group| group.deadline.is_some())
                })
            };
            if !clocks_needed {
                return Ok(());
            }
            let now = self
                .with_binding(|binding| binding.provider.monotonic_now())
                .map_err(|failure| failure.at_site(site))?;
            let mut state = runtime.scheduler.borrow_mut();
            let mut arrived = Vec::new();
            let mut next = until.clone();
            for &id in &scopes {
                if let Some(deadline) = state
                    .groups
                    .get(&id)
                    .and_then(|group| group.deadline.clone())
                {
                    if now
                        .reached(&deadline)
                        .map_err(|failure| failure.at_site(site))?
                    {
                        state.groups.get_mut(&id).unwrap().expired = true;
                        state.signal_group(id);
                    } else {
                        next = earliest(next, Some(&deadline), site)?;
                    }
                }
            }
            let scopes = state.dispatch_scopes(scope);
            for (&timer, (scope, deadline)) in &state.timers {
                if !scopes.contains(scope) {
                    continue;
                }
                let limit = state.effective_deadline(*scope, site)?;
                let limit = earliest(limit, until.as_ref(), site)?;
                if let Some(limit) = limit.as_ref()
                    && deadline != limit
                    && deadline
                        .reached(limit)
                        .map_err(|failure| failure.at_site(site))?
                {
                    continue;
                }
                if now
                    .reached(deadline)
                    .map_err(|failure| failure.at_site(site))?
                {
                    arrived.push(timer);
                } else {
                    next = earliest(next, Some(deadline), site)?;
                }
            }
            for timer in &arrived {
                state.timers.remove(timer);
            }
            for task_scope in state.scopes.values_mut() {
                task_scope.wake_timers(&arrived);
            }
            if !advance || scopes.is_empty() || state.select_scope(scopes).is_some() {
                return Ok(());
            }
            let Some(next) = next else { return Ok(()) };
            if now
                .reached(&next)
                .map_err(|failure| failure.at_site(site))?
            {
                return Ok(());
            }
            drop(state);
            self.wait_until(&next, site)?;
        }
    }

    pub(super) async fn sleep(&self, value: &Scalar, site: Site) -> Result<Scalar> {
        use crate::time_values::sleep_duration;
        let runtime = self.runtime();
        let is_child = {
            let state = runtime.scheduler.borrow();
            state.actor.running.is_some() && state.actor.owned.is_none()
        };
        let deadline = {
            let mut binding = runtime.binding.borrow_mut();
            binding.allow_clock(Capability::Timer, site)?;
            if !is_child && let Scalar::Duration(delay) = value {
                binding
                    .provider
                    .sleep(*delay)
                    .map_err(|failure| failure.at_site(site))?;
                return Ok(Scalar::Unit);
            }
            match value {
                Scalar::Instant(deadline) => deadline.clone(),
                Scalar::Duration(delay) => {
                    sleep_duration(*delay).map_err(|failure| failure.at_site(site))?;
                    binding
                        .provider
                        .monotonic_now()
                        .and_then(|now| now.checked_add(*delay))
                        .map_err(|failure| failure.at_site(site))?
                }
                _ => unreachable!(),
            }
        };
        if is_child {
            let timer = {
                let mut state = runtime.scheduler.borrow_mut();
                let timer = state.next_timer;
                state.next_timer += 1;
                let scope = state.actor.running.expect("sleeping child").0;
                state.timers.insert(timer, (scope, deadline));
                timer
            };
            self.park(Park::Sleep(timer)).await;
        } else {
            self.with_binding(|binding| binding.provider.sleep_until(&deadline))
                .map_err(|failure| failure.at_site(site))?;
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
                if let Some(result) = result {
                    state.wake_channels(scope);
                    return Ok(result);
                }
                state.actor.owned.is_some()
            };
            if owner {
                if !self.turn(scope, true, None, site)? {
                    return Err(deadlock(site));
                }
            } else {
                self.park(Park::Channel(wait)).await;
            }
            self.check()?;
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
        let fifo = &mut state.channels.get_mut(&id).unwrap().fifo;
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
                let winner = available && !time.is_gt();
                let value = if channel.is_none() {
                    if !available {
                        self.cancel(target, site)?;
                    }
                    let value = self.join(target, site)?;
                    if winner { value } else { option(None) }
                } else if winner {
                    ready(pin!(self.exchange(target, None, site)))?
                } else {
                    option(None)
                };
                return Ok(deadline_outcome(value, !winner, available && time.is_eq()));
            }
            let prior = runtime.scheduler.borrow().deadline.clone();
            let effective = match &prior {
                Some(outer)
                    if deadline
                        .reached(outer)
                        .map_err(|failure| failure.at_site(site))? =>
                {
                    outer
                }
                _ => deadline,
            };
            runtime.scheduler.borrow_mut().deadline = Some(effective.clone());
            let ran = self.turn(scope, true, Some(effective), site);
            runtime.scheduler.borrow_mut().deadline = prior.clone();
            let ran = ran?;
            self.check()?;
            if !ran {
                self.with_binding(|binding| binding.provider.sleep_until(effective))
                    .map_err(|failure| failure.at_site(site))?;
            }
            time = self.sample(effective, site)?;
            if !ran && time.is_lt() {
                return Err(site.fail(
                    FailureClass::HostAbort,
                    "timer returned before the deadline",
                ));
            }
        }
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

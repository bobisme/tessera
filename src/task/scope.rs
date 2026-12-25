/// Children that run at the same time, or whose tickets can still be joined.
pub(crate) const MAX_CHILDREN: usize = 256;

const TOO_MANY_TASKS: &str = "task scope permits at most 256 tasks at a time; \
                              one that has ended counts until its ticket is joined";

#[derive(Clone, Copy)]
pub(crate) struct Wait {
    pub(crate) channel: u64,
    pub(crate) send: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ticket(pub(crate) u64, pub(crate) usize);

enum State<J, V> {
    Ready(J),
    Waiting(J, Wait),
    Sleeping(J, Timer),
    JoiningGroup(J, u64),
    Running { cancel: bool },
    Finished(Option<V>),
    Joined,
}

/// What cancelling a parked child does to its job.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Guard {
    /// Hand the job back at once.
    #[default]
    None,
    /// Run the job again, so that it can release what it holds.
    Open,
    /// Let the job go on. It is releasing something already.
    Releasing,
}

/// What a request to stop the program does to a parked child.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum OnStop {
    /// Cancel it, if it is part of a running intake.
    #[default]
    Cancel,
    /// End this intake of its own serve loop.
    EndIntake(u64),
    /// Nothing. It is releasing something, or already has its result and waits
    /// until its children have released what they hold.
    GoOn,
}

struct Child<J, V> {
    path: Path,
    state: State<J, V>,
    guard: Guard,
    on_stop: OnStop,
    /// The running intake that its owner started it in. Without one, it is
    /// part of the same intake as its owner.
    started_in: Option<u64>,
    /// A stop has cancelled it as a part of that intake.
    stopped: bool,
    /// It has not run yet.
    fresh: bool,
    /// It is runnable because it yields.
    yields: bool,
    /// It was cancelled, and still has something to release.
    unwinding: bool,
    /// Nothing will join it: the program never reads its ticket, or has used it
    /// while the child was unwinding.
    detached: bool,
    /// How many releases that still run are around the place where it was
    /// started. Cancelling a task around them does not reach it.
    releases: usize,
    /// That release still runs, and the scope is older than it. The scope
    /// then does not cancel this child when it fails.
    protected: bool,
}

/// A few values by their numbers, in order. A new number is nearly always the
/// largest. A `BTreeMap` does the same, but takes 14 KB more in packaged programs.
struct Numbered<T>(Vec<(usize, T)>);

impl<T> Numbered<T> {
    fn position(&self, number: usize) -> Result<usize, usize> {
        self.0.binary_search_by_key(&number, |entry| entry.0)
    }

    fn get(&self, number: usize) -> Option<&T> {
        self.position(number).ok().map(|at| &self.0[at].1)
    }

    fn get_mut(&mut self, number: usize) -> Option<&mut T> {
        self.position(number).ok().map(|at| &mut self.0[at].1)
    }

    fn insert(&mut self, number: usize, value: T) {
        match self.position(number) {
            Ok(at) => self.0[at].1 = value,
            Err(at) => self.0.insert(at, (number, value)),
        }
    }

    fn iter(&self) -> impl Iterator<Item = (usize, &T)> {
        self.0.iter().map(|(number, value)| (*number, value))
    }

    fn iter_mut(&mut self) -> impl Iterator<Item = (usize, &mut T)> {
        self.0.iter_mut().map(|(number, value)| (*number, value))
    }

    fn values(&self) -> impl Iterator<Item = &T> {
        self.0.iter().map(|(_, value)| value)
    }
}

impl<T> std::ops::Index<usize> for Numbered<T> {
    type Output = T;

    fn index(&self, number: usize) -> &T {
        self.get(number).expect("a child")
    }
}

pub(crate) struct Scope<J, V> {
    id: u64,
    owner: Path,
    /// By their numbers, which only a group uses again: the ticket of a child
    /// that was joined must remain invalid. A child that has ended, and that
    /// nothing can join any more, goes when the next one is spawned.
    children: Numbered<Child<J, V>>,
    next: usize,
    ready: VecDeque<usize>,
    cancelled_timers: Vec<Timer>,
    cancelled_jobs: Vec<(usize, Path, J)>,
    unwound: Vec<usize>,
    /// The numbers that a group can use again.
    reusable: Option<Vec<usize>>,
    primary: Option<(Path, ExecutionFailure)>,
    secondary: BTreeMap<Path, ExecutionFailure>,
}

impl<J, V> Child<J, V> {
    /// A cancelled child stops, unless it is unwinding.
    fn assert_can_park(&mut self) {
        let State::Running { cancel } = self.state else {
            panic!("only a running child can park");
        };
        self.unwinding |= cancel;
        assert!(!cancel || self.guard != Guard::None);
        self.fresh = false;
    }
}

impl<J, V> Scope<J, V> {
    /// Say what cancelling `slot` does from now on, and what a stop does. Call
    /// this before parking it.
    pub(crate) fn guard(&mut self, slot: usize, guard: Guard, on_stop: OnStop) {
        let child = self.child(slot);
        child.guard = guard;
        child.on_stop = on_stop;
    }

    /// The program was asked to stop. End the waits of children that are part
    /// of an intake, and let those children run. A yield is a wait as well, and
    /// so is the time before a child begins.
    /// `owner` says whether the task that opened this scope is part of one.
    pub(crate) fn end_intakes(&mut self, intakes: &mut BTreeMap<u64, bool>, owner: bool) {
        for slot in self.slots() {
            let within = self.in_intake(slot).unwrap_or(owner);
            let child = self.child(slot);
            let waits = matches!(
                child.state,
                State::Waiting(..) | State::Sleeping(..) | State::JoiningGroup(..)
            );
            let ready = matches!(child.state, State::Ready(_));
            if !waits && !(ready && (child.yields || child.fresh)) {
                continue;
            }
            match child.on_stop {
                OnStop::EndIntake(id) => {
                    *intakes.get_mut(&id).expect("a running intake") = true;
                }
                OnStop::Cancel if within => {
                    child.stopped = true;
                    child.unwinding = true;
                }
                _ => continue,
            }
            child.yields = false;
            self.end_wait(slot);
        }
    }

    /// A stop cancels the running child `slot`.
    pub(crate) fn stop(&mut self, slot: usize) {
        self.child(slot).stopped = true;
        self.request_cancel(slot);
    }

    /// Whether a stop has cancelled the child `slot`.
    pub(crate) fn stopped(&self, slot: usize) -> bool {
        self.children[slot].stopped
    }

    /// Whether the child `slot` is part of a running intake, or `None` if it
    /// is exactly when its owner is. What a release starts is not part of the
    /// intakes around the release.
    pub(crate) fn in_intake(&self, slot: usize) -> Option<bool> {
        let child = &self.children[slot];
        match child.started_in {
            Some(_) => Some(true),
            None if child.releases > 0 => Some(false),
            None => None,
        }
    }

    pub(crate) fn start_in(&mut self, slot: usize, intake: Option<u64>) {
        self.child(slot).started_in = intake;
    }

    /// The intake `id` has ended. The children that it started are now part of
    /// the `outer` one of the same task, if any. If a stop ended it, they are
    /// cancelled.
    pub(crate) fn leave_intake(&mut self, id: u64, outer: Option<u64>, stopped: bool) {
        // Without a stop, the loop holds an item that `work` has not seen yet. So
        // this must not allocate then, which could end the process.
        let mut left = Vec::new();
        for (slot, child) in self.children.iter_mut() {
            if child.started_in == Some(id) {
                child.started_in = outer;
                if stopped {
                    child.stopped = true;
                    left.push(slot);
                }
            }
        }
        for slot in left {
            self.request_cancel(slot);
        }
    }

    /// Let a parked child run, so that its wait can fail.
    fn end_wait(&mut self, slot: usize) {
        self.unwound.push(slot);
        let child = self.children.get_mut(slot).expect("a child");
        let job = match std::mem::replace(&mut child.state, State::Finished(None)) {
            State::Ready(job) => {
                child.state = State::Ready(job);
                return; // It is in the queue already.
            }
            State::Waiting(job, _) | State::JoiningGroup(job, _) => job,
            State::Sleeping(job, timer) => {
                self.cancelled_timers.push(timer);
                job
            }
            _ => unreachable!("a parked child"),
        };
        child.state = State::Ready(job);
        self.ready.push_back(slot);
    }

    pub(crate) fn shield(&mut self, slot: usize, releases: usize, protected: bool) {
        let child = self.child(slot);
        child.releases = releases;
        child.protected = protected;
    }

    /// A release has ended, and `releases` are still around it. The children
    /// that it started are now part of the `intake` that the task runs, like
    /// others that it starts. `protects` says that one of the other releases
    /// is younger than the scope.
    pub(crate) fn end_release(&mut self, releases: usize, protects: bool, intake: Option<u64>) {
        let failed = self.primary.is_some();
        for slot in self.slots() {
            let child = self.child(slot);
            if child.releases <= releases {
                continue;
            }
            child.releases = releases;
            child.started_in = intake;
            if !protects && std::mem::take(&mut child.protected) && failed {
                self.request_cancel(slot);
            }
        }
    }

    /// The parked children that a cancellation from outside still reaches
    /// while the owner releases something: those older than the release.
    fn older(&self) -> impl Iterator<Item = usize> + '_ {
        let older = |child: &Child<J, V>| {
            let parked = !matches!(
                child.state,
                State::Running { .. } | State::Finished(_) | State::Joined
            );
            parked && child.releases == 0 && !child.unwinding
        };
        let children = self.children.iter();
        children.filter_map(move |(slot, child)| older(child).then_some(slot))
    }

    pub(crate) fn has_older(&self) -> bool {
        self.older().next().is_some()
    }

    pub(crate) fn cancel_older(&mut self) {
        for slot in self.older().collect::<Vec<_>>() {
            self.request_cancel(slot);
        }
    }

    pub(crate) fn shielded(&self, slot: usize) -> bool {
        self.children[slot].releases > 0
    }

    /// The jobs that were told to unwind since the last call.
    pub(crate) fn take_unwound(&mut self) -> Vec<&J> {
        let slots = std::mem::take(&mut self.unwound);
        let job = |slot: usize| match &self.children.get(slot)?.state {
            State::Ready(job) => Some(job),
            _ => None,
        };
        slots.into_iter().filter_map(job).collect()
    }

    /// Jobs that were cancelled and not taken yet.
    pub(crate) fn cancelled_jobs(&self) -> &[(usize, Path, J)] {
        &self.cancelled_jobs
    }

    pub(crate) fn has_running(&self) -> bool {
        let running = |child: &Child<J, V>| matches!(child.state, State::Running { .. });
        self.children.values().any(running)
    }

    /// Whether a cancelled child still has something to release.
    pub(crate) fn unwinding(&self, slot: usize) -> bool {
        let child = &self.children[slot];
        child.unwinding && !matches!(child.state, State::Finished(_) | State::Joined)
    }

    /// Make one waiting child runnable, although its wait is not over.
    pub(crate) fn interrupt_wait(&mut self) -> Option<usize> {
        let waiting = |child: &Child<J, V>| matches!(child.state, State::Waiting(..));
        let mut children = self.children.iter_mut();
        let (slot, child) = children.find(|(_, child)| waiting(child))?;
        let State::Waiting(job, _) = std::mem::replace(&mut child.state, State::Finished(None))
        else {
            unreachable!()
        };
        child.state = State::Ready(job);
        self.ready.push_back(slot);
        Some(slot)
    }

    /// Cancel every child without letting it release anything.
    pub(crate) fn abandon(&mut self) {
        for (_, child) in self.children.iter_mut() {
            child.guard = Guard::None;
            child.protected = false;
            child.unwinding = false;
        }
        self.cancel_all();
    }

    /// Use the ticket of a child that has finished or was cancelled. A child
    /// that is still unwinding goes on without it.
    pub(crate) fn settle(
        &mut self,
        owner: &Path,
        ticket: Ticket,
    ) -> Result<Option<V>, ExecutionFailure> {
        if let Some(value) = self.join(owner, ticket)? {
            return Ok(value);
        }
        let child = self.child(ticket.1);
        assert!(child.unwinding, "completed or cancelled child");
        child.detached = true;
        Ok(None)
    }
}

impl<J, V> Scope<J, V> {
    pub(crate) fn new(id: u64, owner: Path) -> Self {
        Self {
            id,
            owner,
            children: Numbered(Vec::new()),
            next: 0,
            ready: VecDeque::new(),
            cancelled_timers: Vec::new(),
            cancelled_jobs: Vec::new(),
            unwound: Vec::new(),
            reusable: None,
            primary: None,
            secondary: BTreeMap::new(),
        }
    }

    pub(crate) fn new_group(id: u64, owner: Path) -> Self {
        Self {
            reusable: Some(Vec::new()),
            ..Self::new(id, owner)
        }
    }

    pub(crate) fn spawn(&mut self, path: Path, job: J) -> Result<Ticket, ExecutionFailure> {
        let child = Child {
            path,
            state: State::Ready(job),
            guard: Guard::None,
            on_stop: OnStop::Cancel,
            started_in: None,
            stopped: false,
            fresh: true,
            yields: false,
            unwinding: false,
            detached: false,
            releases: 0,
            protected: false,
        };
        let slot = if let Some(slot) = self.reusable.as_mut().and_then(Vec::pop) {
            slot
        } else {
            self.forget_ended();
            if self.children.0.len() == MAX_CHILDREN {
                return Err(ExecutionFailure::new(
                    FailureClass::ResourceLimit,
                    "spawn",
                    TOO_MANY_TASKS,
                ));
            }
            let slot = self.next;
            self.next += 1;
            slot
        };
        self.children.insert(slot, child);
        self.ready.push_back(slot);
        Ok(Ticket(self.id, slot))
    }

    /// Drop the children that have ended and that nothing can join, except one
    /// whose cancelled job was not taken yet.
    fn forget_ended(&mut self) {
        let jobs = &self.cancelled_jobs;
        self.children.0.retain(|(slot, child)| match child.state {
            State::Finished(_) if !child.detached => true,
            State::Finished(_) | State::Joined => jobs.iter().any(|job| job.0 == *slot),
            _ => true,
        });
        // Children that were cancelled before their turn are still in the queue.
        if self.ready.len() > 2 * MAX_CHILDREN {
            let children = &self.children;
            self.ready.retain(|&slot| children.get(slot).is_some());
        }
    }

    /// Give the next child this number, which must be a new one.
    #[allow(dead_code)] // Only packaged builds number the children of all scopes.
    pub(crate) fn number_from(&mut self, next: usize) {
        self.next = next;
    }

    /// The program never reads this ticket.
    pub(crate) fn detach(&mut self, ticket: Ticket) {
        self.child(ticket.1).detached = true;
    }

    fn child(&mut self, slot: usize) -> &mut Child<J, V> {
        self.children.get_mut(slot).expect("a child")
    }

    fn slots(&self) -> Vec<usize> {
        self.children.iter().map(|(slot, _)| slot).collect()
    }

    pub(crate) fn next(&mut self) -> Option<(usize, Path, J)> {
        while let Some(slot) = self.ready.pop_front() {
            if let Some(job) = self.take_ready(slot) {
                return Some(job);
            }
        }
        None
    }

    pub(crate) fn runnable(&self) -> Vec<(Path, usize)> {
        let mut runnable: Vec<_> = self
            .children
            .iter()
            .filter(|(_, child)| matches!(child.state, State::Ready(_)))
            .map(|(slot, child)| (child.path.clone(), slot))
            .collect();
        runnable.sort_unstable();
        runnable
    }

    pub(crate) fn has_runnable(&self) -> bool {
        self.children
            .values()
            .any(|child| matches!(child.state, State::Ready(_)))
    }

    pub(crate) fn take_runnable(&mut self, slot: usize) -> (usize, Path, J) {
        self.ready.retain(|&ready| ready != slot);
        self.take_ready(slot).expect("selected runnable child")
    }

    fn take_ready(&mut self, slot: usize) -> Option<(usize, Path, J)> {
        let child = self.children.get_mut(slot)?;
        if !matches!(child.state, State::Ready(_)) {
            return None;
        }
        child.yields = false;
        let State::Ready(job) = std::mem::replace(
            &mut child.state,
            State::Running {
                cancel: child.unwinding,
            },
        ) else {
            unreachable!()
        };
        Some((slot, child.path.clone(), job))
    }

    pub(crate) fn park(&mut self, slot: usize, job: J, wait: Wait) {
        let child = self.child(slot);
        child.assert_can_park();
        child.state = State::Waiting(job, wait);
    }

    pub(crate) fn yield_ready(&mut self, slot: usize, job: J) {
        let child = self.child(slot);
        child.assert_can_park();
        child.state = State::Ready(job);
        child.yields = true;
        self.ready.push_back(slot);
    }

    pub(crate) fn sleep(&mut self, slot: usize, job: J, timer: Timer) {
        let child = self.child(slot);
        child.assert_can_park();
        child.state = State::Sleeping(job, timer);
    }

    pub(crate) fn park_group(&mut self, slot: usize, job: J, group: u64) {
        let child = self.child(slot);
        child.assert_can_park();
        child.state = State::JoiningGroup(job, group);
    }

    pub(crate) fn wake_group(&mut self, slot: usize, group: u64) {
        let child = self.children.get_mut(slot).expect("a child");
        if matches!(child.state, State::JoiningGroup(_, id) if id == group) {
            let State::JoiningGroup(job, _) =
                std::mem::replace(&mut child.state, State::Finished(None))
            else {
                unreachable!()
            };
            child.state = State::Ready(job);
            self.ready.push_back(slot);
        }
    }

    pub(crate) fn wake_timers(&mut self, timers: &[Timer]) {
        for (slot, child) in self.children.iter_mut() {
            if matches!(&child.state, State::Sleeping(_, timer) if timers.binary_search(timer).is_ok())
            {
                let State::Sleeping(job, _) =
                    std::mem::replace(&mut child.state, State::Finished(None))
                else {
                    unreachable!()
                };
                child.state = State::Ready(job);
                self.ready.push_back(slot);
            }
        }
    }

    pub(crate) fn take_cancelled_timers(&mut self) -> Vec<Timer> {
        std::mem::take(&mut self.cancelled_timers)
    }

    pub(crate) fn take_cancelled_jobs(&mut self) -> Vec<(usize, Path, J)> {
        let mut jobs = std::mem::take(&mut self.cancelled_jobs);
        jobs.sort_unstable_by(|left, right| left.1.cmp(&right.1));
        jobs
    }

    pub(crate) fn sleeping(&self) -> bool {
        self.children
            .values()
            .any(|child| matches!(child.state, State::Sleeping(..)))
    }

    pub(crate) fn wake(&mut self, mut ready: impl FnMut(Wait) -> bool) {
        for (slot, child) in self.children.iter_mut() {
            if matches!(&child.state, State::Waiting(_, wait) if ready(*wait)) {
                let State::Waiting(job, _) =
                    std::mem::replace(&mut child.state, State::Finished(None))
                else {
                    unreachable!()
                };
                child.state = State::Ready(job);
                self.ready.push_back(slot);
            }
        }
    }

    pub(crate) fn unfinished(&self) -> bool {
        self.children
            .values()
            .any(|child| !matches!(child.state, State::Finished(_) | State::Joined))
    }

    #[allow(dead_code)] // Only native task drivers ask.
    pub(crate) fn waiting(&self) -> bool {
        self.children.values().any(|child| {
            matches!(
                child.state,
                State::Waiting(..) | State::Sleeping(..) | State::JoiningGroup(..)
            )
        })
    }

    pub(crate) fn cancelled(&self, slot: usize) -> bool {
        matches!(self.children[slot].state, State::Running { cancel: true })
    }

    pub(crate) fn failed(&self) -> bool {
        self.primary.is_some()
    }

    pub(crate) fn complete(&mut self, slot: usize, outcome: Result<Option<V>, ExecutionFailure>) {
        let child = self.child(slot);
        assert!(matches!(child.state, State::Running { .. }));
        match outcome {
            Ok(_) if child.detached => child.state = State::Joined,
            Ok(value) => child.state = State::Finished(value),
            Err(failure) => {
                child.state = State::Finished(None);
                let path = child.path.clone();
                self.fail(path, failure);
            }
        }
    }

    pub(crate) fn owner_failed(&mut self, failure: ExecutionFailure) {
        self.fail(self.owner.clone(), failure);
    }

    pub(crate) fn cleanup_failed(&mut self, failure: ExecutionFailure) {
        if let Some((_, primary)) = &mut self.primary {
            primary.push_cleanup(failure);
        } else {
            self.owner_failed(failure);
        }
    }

    fn fail(&mut self, path: Path, failure: ExecutionFailure) {
        if self.primary.is_some() {
            self.secondary.insert(path, failure);
        } else {
            self.primary = Some((path, failure));
            self.cancel_all();
        }
    }

    pub(crate) fn cancel_all(&mut self) {
        for slot in self.slots() {
            if !self.children[slot].protected {
                self.request_cancel(slot);
            }
        }
    }

    pub(crate) fn request_cancel(&mut self, slot: usize) {
        let child = self.children.get_mut(slot).expect("a child");
        match &mut child.state {
            State::Running { cancel } => *cancel = true,
            State::Finished(_) | State::Joined => {}
            // A stop lets a task run on that has nothing to release.
            _ if child.unwinding && child.guard != Guard::None => {}
            _ if child.guard == Guard::Releasing => child.unwinding = true,
            _ if child.guard == Guard::Open => {
                child.unwinding = true;
                self.end_wait(slot);
            }
            _ => {
                let job = match std::mem::replace(&mut child.state, State::Finished(None)) {
                    State::Ready(job) | State::Waiting(job, _) | State::JoiningGroup(job, _) => job,
                    State::Sleeping(job, timer) => {
                        self.cancelled_timers.push(timer);
                        job
                    }
                    _ => unreachable!(),
                };
                self.cancelled_jobs.push((slot, child.path.clone(), job));
            }
        }
    }

    fn owned_child(
        &mut self,
        owner: &Path,
        ticket: Ticket,
        operation: &'static str,
    ) -> Result<&mut Child<J, V>, ExecutionFailure> {
        if self.id == ticket.0
            && self.owner == *owner
            && let Some(child) = self.children.get_mut(ticket.1)
            && !matches!(child.state, State::Joined)
            && !child.detached
        {
            return Ok(child);
        }
        Err(ExecutionFailure::new(
            FailureClass::Precondition,
            operation,
            "task ticket belongs to a different scope or has already been joined",
        ))
    }

    pub(crate) fn cancel(&mut self, owner: &Path, ticket: Ticket) -> Result<(), ExecutionFailure> {
        self.owned_child(owner, ticket, "cancel")?;
        self.request_cancel(ticket.1);
        Ok(())
    }

    pub(crate) fn join_ready(
        &mut self,
        owner: &Path,
        ticket: Ticket,
    ) -> Result<bool, ExecutionFailure> {
        Ok(matches!(
            self.owned_child(owner, ticket, "joinUntil")?.state,
            State::Finished(_)
        ))
    }

    /// Outer `None` means waiting; inner `None` means cancelled.
    pub(crate) fn join(
        &mut self,
        owner: &Path,
        ticket: Ticket,
    ) -> Result<Option<Option<V>>, ExecutionFailure> {
        let child = self.owned_child(owner, ticket, "join")?;
        Ok(if let State::Finished(value) = &mut child.state {
            let value = value.take();
            child.state = State::Joined;
            if let Some(reusable) = &mut self.reusable {
                reusable.push(ticket.1);
            }
            Some(value)
        } else {
            None
        })
    }

    pub(crate) fn finish(self) -> Result<(), ExecutionFailure> {
        assert!(
            self.children
                .values()
                .all(|child| { matches!(child.state, State::Finished(_) | State::Joined) })
        );
        let Some((path, mut failure)) = self.primary else {
            return Ok(());
        };
        failure.annotate_task(&path);
        for (path, secondary) in self.secondary {
            failure.secondary_task(&path, secondary);
        }
        Err(failure)
    }
}

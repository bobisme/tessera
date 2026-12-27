//! Structured tasks, task groups and channels of a packaged program. Each task
//! has its own stack and one runs at a time: a task runs until it must wait, and
//! an owner that waits runs its children from its own stack. The interpreter
//! schedules in the same order, with the same `Scope` and `Fifo`; the table in
//! `launcher-v1.md` states that order.
//!
//! A suspended task is never dropped, because its frames own values. Cancelling
//! it resumes the call it waits in, which reports the cancellation; the body
//! then leaves through its own failure path and releases what it owns.
use super::{
    Invocation, OpenFile, Report, ScopedFile, Sockets, Success, Waiting, abandon_file,
    flat_wire::FAILURE_WORDS,
    rows_v1::{self, Block},
    wire::{Diagnostic, Op},
};
use corosensei::{
    Coroutine, CoroutineResult, Yielder,
    stack::{Stack, StackPointer},
};
use fifo::{Fifo, Receive, Send};
use scope::{Guard, OnStop, Scope, Wait};
pub(crate) use scope::{Path, Ticket};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, VecDeque},
    ffi::c_void,
    mem::ManuallyDrop,
    num::NonZeroUsize,
    ptr,
    sync::atomic::{AtomicPtr, AtomicUsize, Ordering::Relaxed},
};

#[path = "bracket_stacks_v1.rs"]
pub(crate) mod brackets;
#[path = "../../src/task/fifo.rs"]
#[allow(dead_code)]
mod fifo;
#[path = "stdin_v1.rs"]
mod input;
#[path = "loop_stacks_v1.rs"]
mod loops;
#[allow(dead_code)] // Also serves simulations.
mod scope {
    use super::Fault as ExecutionFailure;
    use std::{
        collections::{BTreeMap, VecDeque},
        fmt,
    };
    type Timer = u64;
    pub(super) enum FailureClass {
        ResourceLimit,
        Precondition,
    }
    include!("../../src/task/path.rs");
    task_path!();
    include!("../../src/task/scope.rs");

    impl<J, V> Scope<J, V> {
        /// The job of a child that is suspended and not cancelled.
        pub(super) fn suspended(&self, slot: usize) -> Option<&J> {
            match &self.children[slot].state {
                State::Ready(job)
                | State::Waiting(job, _)
                | State::Sleeping(job, _)
                | State::JoiningGroup(job, _) => Some(job),
                _ => None,
            }
        }
    }
}

unsafe extern "C" {
    /// The first argument selects the body of a task; the invocation context
    /// and its captured values follow.
    fn tessera_task_entry_v1(args: *const u64, results: *mut u64, failure: *mut u64) -> u32;
}

const MAX_ACTIVE: usize = 64;
const MAX_CHANNELS: usize = 256;
const MAX_CAPACITY: u64 = 4096;
/// Generated code and Rust touch every page of a large frame in order. C
/// library frames do not, so the guard is larger than any of those.
const GUARD: usize = 64 << 10;
/// Address space for one stack and its guard. Only touched pages use memory,
/// and it is too small for a huge page.
/// Recursion has its own stack, and other calls nest at most 64 deep, so this holds a
/// frame of 14 KiB for each above [`RESERVE`]; a thousand live collections make
/// one about that large.
const SPACE: usize = 1 << 20;
/// Stack that a task must have left to start a provider call. The call can then
/// not run out halfway, which would cut a line of output in two. From the base
/// of its stack, a read of a 4000-byte path takes 14 KB in the packaged launcher
/// and 23 KB in one without optimization. A task that receives and answers a
/// 90 KB HTTP request touches 20 KB in the packaged launcher.
const RESERVE: usize = 64 << 10;
/// Why a task stops before its result.
pub(super) enum Stop {
    /// A failure elsewhere, or its owner, cancelled it. Nothing to report.
    Cancelled,
    Failed(Report),
}

/// A failure in the shared scope state machine: one of a site's static checks,
/// by message, until its diagnostic is known.
pub(super) enum Fault {
    Check(&'static str),
    Report(Report),
}

impl Fault {
    fn new(_: scope::FailureClass, _: &str, message: &'static str) -> Self {
        Self::Check(message)
    }

    fn annotate_task(&mut self, path: &Path) {
        if let Self::Report(report) = self {
            report.annotate(&format!(" [task {path}]"));
        }
    }

    fn secondary_task(&mut self, path: &Path, failure: Self) {
        if let (Self::Report(report), Self::Report(failure)) = (self, failure) {
            report.secondary(&path.to_string(), failure);
        }
    }

    fn push_cleanup(&mut self, failure: Self) {
        if let (Self::Report(report), Self::Report(failure)) = (self, failure) {
            report.cleanup.push(failure);
        }
    }
}

/// One stack above its guard. A finished task leaves it to the next one. It
/// stays mapped until the process ends, unless a stack has been refused.
struct Memory(ptr::NonNull<c_void>);

impl Memory {
    fn new() -> Option<Self> {
        let flags = libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE | libc::MAP_STACK;
        let access = libc::PROT_READ | libc::PROT_WRITE;
        let start = unsafe { libc::mmap(ptr::null_mut(), SPACE, access, flags, -1, 0) };
        if start == libc::MAP_FAILED {
            return None;
        }
        if unsafe { libc::mprotect(start, GUARD, libc::PROT_NONE) } != 0 {
            unsafe { libc::munmap(start, SPACE) };
            return None;
        }
        ptr::NonNull::new(start).map(Self)
    }

    /// As much address space as a stack takes, which nothing can use.
    fn reserve() -> Option<Self> {
        let flags = libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE;
        let start = unsafe { libc::mmap(ptr::null_mut(), SPACE, libc::PROT_NONE, flags, -1, 0) };
        if start == libc::MAP_FAILED {
            return None;
        }
        ptr::NonNull::new(start).map(Self)
    }

    /// Give the address space back.
    fn unmap(self) {
        // SAFETY: the mapping is private to this value, and no task is on it.
        unsafe { libc::munmap(self.0.as_ptr(), SPACE) };
    }
}

// SAFETY: the mapping is private to this value, and its lowest pages are a
// guard that no access is allowed to touch.
unsafe impl Stack for Memory {
    fn base(&self) -> StackPointer {
        self.0.addr().checked_add(SPACE).expect("a mapping")
    }

    fn limit(&self) -> StackPointer {
        self.0.addr()
    }
}

/// The lowest address of the running task's stack, or zero.
static RUNNING: AtomicUsize = AtomicUsize::new(0);
/// The text for a task that runs out of stack.
static EXHAUSTED: AtomicPtr<u8> = AtomicPtr::new(ptr::null_mut());
static EXHAUSTED_LEN: AtomicUsize = AtomicUsize::new(0);

/// Runs on its own stack and calls only async-signal-safe functions.
unsafe extern "C" fn fault(_: i32, info: *mut libc::siginfo_t, _: *mut c_void) {
    let at = unsafe { (*info).si_addr() } as usize;
    let low = RUNNING.load(Relaxed);
    if low != 0 && (low..low + GUARD).contains(&at) {
        unsafe {
            let text = EXHAUSTED.load(Relaxed);
            libc::write(2, text.cast(), EXHAUSTED_LEN.load(Relaxed));
            libc::write(2, c"\n".as_ptr().cast(), 1);
            libc::_exit(1);
        }
    }
    // Not ours: return to the faulting access without this handler.
    unsafe { libc::signal(libc::SIGSEGV, libc::SIG_DFL) };
}

/// Whether the running task can start a provider call. The entry runs on the
/// stack of the process, which this does not measure; see `launcher-v1.md`.
/// A release may use half of the reserve, so it can still do something after a
/// body that stopped here.
fn has_room(releasing: bool) -> bool {
    let low = RUNNING.load(Relaxed);
    let here = 0u8;
    let reserve = if releasing { RESERVE / 2 } else { RESERVE };
    low == 0 || (&raw const here).addr() >= low + GUARD + reserve
}

/// Run something on another stack that is larger than any task's. There is
/// nothing to check there, as on the stack of the process.
pub(crate) fn off_task<T>(run: impl FnOnce() -> T) -> T {
    let low = RUNNING.swap(0, Relaxed);
    let result = run();
    RUNNING.store(low, Relaxed);
    result
}

/// Make the stack that signal handlers run on, and report a task that uses up
/// its own. A handler can interrupt a task that has almost no stack left, and the
/// report can come on top of that handler. So there is room for two frames of the
/// kernel, which can need some 11 KiB each on processors with large registers.
pub(crate) fn handler_stack() {
    static HANDLER_STACK: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    if !HANDLER_STACK.load(Relaxed).is_null() {
        return;
    }
    unsafe {
        let size = 64 << 10;
        let space = libc::malloc(size);
        HANDLER_STACK.store(space, Relaxed);
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = fault as *const () as usize;
        action.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
        let stack = libc::stack_t {
            ss_sp: space,
            ss_flags: 0,
            ss_size: size,
        };
        // Without a handler the guard still stops the process.
        if !space.is_null() && libc::sigaltstack(&stack, ptr::null_mut()) == 0 {
            libc::sigaction(libc::SIGSEGV, &action, ptr::null_mut());
        }
    }
}

type Ended = Result<Option<Block>, Report>;
type Body = Coroutine<(), (), Ended, Memory>;

struct Job {
    /// The step that spawned it.
    site: usize,
    rights: Rights,
    kept: Kept,
    state: Progress,
}

/// What a task keeps while it is parked. Its stack has everything else.
#[derive(Default)]
struct Kept {
    next_child: u64,
    /// The group this task has open, inside every scope of its own.
    group: Option<(u64, usize)>,
    /// The brackets that it is in, from the outermost.
    brackets: Vec<Bracket>,
    /// Set while the task releases something: the first scope opened since.
    shield: Option<Since>,
    /// How many releases of the task are running, one inside the other.
    releases: u16,
    /// A request to stop the program does not end the current wait: part of a
    /// message is sent, or only children have to end.
    goes_on: bool,
    /// The run of the `next` function of a serve loop that it is in.
    intake: Option<Intake>,
}

/// What a task had open when something began that cleans up after itself.
#[derive(Clone, Copy, Default)]
pub(super) struct Floor {
    scopes: usize,
    /// The number of the last file that was opened before.
    file: u64,
}

/// The scopes opened since a release began. This is one more than the number of
/// the first, so that a task, which moves at each turn, stays small.
#[derive(Clone, Copy)]
struct Since(std::num::NonZeroU64);

impl Since {
    fn new(first: u64) -> Self {
        Self(std::num::NonZeroU64::MIN.saturating_add(first))
    }

    fn is_older(self, scope: u64) -> bool {
        scope < self.0.get() - 1
    }
}

/// The number of an intake. They begin at one for the same reason.
type Intake = std::num::NonZeroU64;

/// A server that runs for long starts more than 2^32 tasks. No test does.
const _: fn(&Kept) -> &u64 = |kept| &kept.next_child;

impl Kept {
    fn releasing(&self) -> bool {
        self.brackets.iter().any(|bracket| bracket.releasing)
    }
}

struct Bracket {
    site: usize,
    releasing: bool,
}

/// The shield that was there before.
struct Shield(Option<Since>, Option<Intake>);

impl Job {
    fn new(site: usize, rights: Rights, body: u64, captures: Block) -> Self {
        Self {
            site,
            rights,
            kept: Kept::default(),
            state: Progress::Fresh(body, captures),
        }
    }
}

/// The capabilities a task may use: a bit for each name in the metadata.
#[derive(Clone, Copy)]
struct Rights(u64);

impl Rights {
    /// The entry may use whatever the launch grants.
    const ALL: Self = Self(u64::MAX);
}

enum Progress {
    /// The number of its body and its captured values.
    Fresh(u64, Block),
    Suspended(Started),
}

struct Started {
    body: Body,
    yielder: *const Yielder<(), ()>,
    /// The lowest address of its stack.
    limit: usize,
}

enum Park {
    Channel(Wait),
    Yield,
    /// Until this timer is due.
    Sleep(u64),
    /// Until a task of this group ends.
    Group(u64),
}

/// What a wait does when no task below it is ready.
#[derive(Clone, Copy, PartialEq)]
enum Idle {
    Return,
    /// Wait for the clock if a task below sleeps.
    NextTimer,
    /// Wait until the limit, even if no task sleeps.
    Limit,
    /// The same, but only until this timer of the owner is due.
    Timer(u64),
}

/// The tasks of one `mapConcurrent` or `both`. They live in a scope of their
/// own with the same number.
struct Group {
    /// The task that waits for the group and steps aside meanwhile. Without
    /// one, the entry or the owner of a scope runs the group itself.
    owner: Option<Ticket>,
    rights: Rights,
    limit: usize,
    count: u64,
    /// The next item to start.
    next: u64,
    /// When to cancel the items and end without a result.
    deadline: Option<i64>,
    /// The deadline has passed. Nothing of the group runs any more, until its
    /// owner has cancelled it.
    expired: bool,
    /// It has its result, and only tasks that release something are left.
    closing: bool,
    /// Whether its tasks can have something to release.
    brackets: bool,
    /// Whether to look at the clock before the next step, as after each wait.
    look: bool,
    /// Unfinished and uncollected items, in the order of their start.
    active: Vec<(u64, Ticket)>,
    /// Whether an item may have ended since the last search for one.
    ended: bool,
    /// The result that generated code takes next.
    result: Option<Block>,
}

impl Group {
    /// Whether the deadline is still ahead.
    fn timed(&self) -> bool {
        self.deadline.is_some() && !self.expired && !self.closing
    }

    /// An expired group runs nothing until its owner has cancelled it.
    fn stopped(&self) -> bool {
        self.expired && !self.closing
    }
}

/// An operation with a deadline whose scope owner runs children meanwhile.
struct TimedWait {
    scope: u64,
    /// The child that `joinUntil` cancels at the deadline.
    target: Option<Ticket>,
    deadline: i64,
    /// The child was cancelled while it waited for children of its own.
    expired: bool,
}

struct Channel {
    scope: u64,
    receiver: Option<Ticket>,
    fifo: Fifo<Block>,
}

struct Actor {
    path: Path,
    kept: Kept,
    rights: Rights,
    /// The child that runs, unless it is the entry.
    running: Option<Ticket>,
    /// Scopes this task has open, and the steps that opened them.
    owned: Vec<(u64, usize)>,
    park: Option<Park>,
    yielder: *const Yielder<(), ()>,
    /// Set to resume a suspended task that must leave.
    cancelled: bool,
    /// The wait that the task was resumed from can never end.
    stuck: bool,
    /// The budget that does not apply while the task releases something.
    suspended: Option<i64>,
}

impl Default for Actor {
    fn default() -> Self {
        Self {
            path: Path::default(),
            kept: Kept::default(),
            rights: Rights::ALL,
            running: None,
            owned: Vec::new(),
            park: None,
            yielder: ptr::null(),
            cancelled: false,
            stuck: false,
            suspended: None,
        }
    }
}

#[derive(Default)]
pub(super) struct Tasks {
    actor: Actor,
    /// Open scopes and running tasks, each of which holds a stack frame.
    active: usize,
    next_scope: u64,
    next_ticket: usize,
    scopes: BTreeMap<u64, Scope<Job, Block>>,
    groups: BTreeMap<u64, Group>,
    /// The scope whose child ran last.
    last: Option<u64>,
    /// The child whose task opened a scope.
    parents: BTreeMap<u64, Ticket>,
    /// The open files of every task. Those of one task are in order. A list in
    /// each task would add 4 KB, for each place that moves or drops a task.
    files: Vec<OpenFile>,
    next_file: u64,
    next_channel: u64,
    channels: BTreeMap<u64, Channel>,
    next_timer: u64,
    /// When each sleeping task goes on, and when each wait for a socket ends at
    /// the latest.
    timers: BTreeMap<u64, i64>,
    /// Timers whose sockets are ready.
    woken: Vec<u64>,
    /// Scopes whose owners wait for a socket.
    at_sockets: Vec<u64>,
    /// The earliest deadline around the running task. It limits calls that
    /// block. A task that waits is cancelled at its deadline instead.
    budget: Option<i64>,
    /// Operations with a deadline on the call stack, outermost first.
    timed: Vec<TimedWait>,
    /// The deadline of the next group, and whether it has passed already.
    deadline: Option<(i64, bool)>,
    /// How the last operation with a deadline ended, and what it leaves for
    /// generated code to take. Nothing switches before that.
    ended: u64,
    taken: VecDeque<Block>,
    /// Receivers captured by the next task.
    receivers: BTreeSet<u64>,
    /// Rights of the next task.
    delegated: Option<Rights>,
    /// Stacks of finished tasks, for the next ones.
    stacks: Vec<Memory>,
    /// Address space to give back when a stack is refused. Cancelling the other
    /// tasks, the report and the releases need memory, and its refusal would end
    /// the process (bn-85nop).
    reserve: Option<Memory>,
    /// A stack has been refused, so finished tasks give theirs back.
    crowded: bool,
    /// Whether the next group can have something to release.
    holds: bool,
    /// The bracket whose body comes next. Nothing switches before that.
    armed: Option<brackets::Armed>,
    /// How the body ended whose release begins, and its value.
    outcome: (u64, [u64; 2]),
    /// The task whose wait must fail, because nothing can end it.
    stuck: Option<Ticket>,
    /// A wait has seen a request to stop the program.
    stopped: bool,
    /// A wait has seen that a signal cancelled the whole program.
    all_cancelled: bool,
    /// Present since the first serve loop, or since the program asked to stop.
    loops: Option<ptr::NonNull<loops::Loops>>,
}

impl Tasks {
    pub(super) fn idle(&self) -> bool {
        self.actor.owned.is_empty() && self.actor.kept.group.is_none() && self.files.is_empty()
    }

    /// The place of the innermost open file of the running task.
    #[inline(never)]
    fn innermost(&self) -> Option<usize> {
        let running = self.actor.running;
        self.files.iter().rposition(|file| file.owner == running)
    }

    /// The file that this `withFile` of the running task opened.
    pub(super) fn file(&mut self, site: impl Fn(usize) -> bool) -> Option<&mut OpenFile> {
        let running = self.actor.running;
        let found = |file: &&mut OpenFile| file.owner == running && site(file.site);
        self.files.iter_mut().find(found)
    }

    pub(super) fn open_file(&mut self, site: usize, file: Box<dyn ScopedFile>) {
        self.next_file += 1;
        self.files.push(OpenFile {
            site,
            file,
            owner: self.actor.running,
            number: self.next_file,
            next_scope: self.next_scope,
        });
    }

    /// The innermost file of the running task, if this step opened it.
    pub(super) fn close_file(&mut self, site: usize) -> Option<OpenFile> {
        let place = self.innermost()?;
        (self.files[place].site == site).then(|| self.files.remove(place))
    }

    /// Whether the running step is inside a `withFile`, its own or one around
    /// the scope of its task. Files of other tasks do not count.
    pub(super) fn in_file(&self) -> bool {
        let mut task = self.actor.running;
        let mut scope = u64::MAX;
        while !self.files.is_empty() {
            let around = |file: &OpenFile| file.owner == task && file.next_scope <= scope;
            if self.files.iter().any(around) {
                return true;
            }
            let Some(Ticket(outer, _)) = task else { break };
            scope = outer;
            task = self.parents.get(&scope).copied();
        }
        false
    }

    fn floor(&self) -> Floor {
        Floor {
            scopes: self.actor.owned.len(),
            file: self.next_file,
        }
    }

    /// The file to close next, if it was opened inside every open scope.
    fn abandoned(&mut self, floor: Floor) -> Option<OpenFile> {
        let place = self.innermost()?;
        let file = &self.files[place];
        let inside = self.owned().is_none_or(|scope| scope < file.next_scope);
        (file.number > floor.file && inside).then(|| self.files.remove(place))
    }

    /// Whether a task runs, or the entry owns a scope.
    pub(super) fn active(&self) -> bool {
        self.current().is_some()
    }

    /// Whether the running task was given this capability.
    pub(super) fn allows(&self, capability: &str, names: &[&str]) -> bool {
        let Rights(rights) = self.actor.rights;
        rights == u64::MAX
            || names
                .iter()
                .position(|name| *name == capability)
                .is_some_and(|bit| rights >> bit & 1 != 0)
    }

    /// Check that the running task can start a provider call: `Ok(false)` if it
    /// has too little stack left. A cancelled task only releases what it owns.
    pub(super) fn start_call(&self) -> Result<bool, ()> {
        if self.cancelled() {
            return Err(());
        }
        Ok(has_room(self.actor.kept.releasing()))
    }

    fn owned(&self) -> Option<u64> {
        self.actor.owned.last().map(|&(scope, _)| scope)
    }

    pub(super) fn path(&self) -> &Path {
        &self.actor.path
    }

    pub(super) fn budget(&self) -> Option<i64> {
        self.budget
    }

    /// The budget of a child that the running task runs while it waits in the
    /// scope `root`.
    fn child_budget(&self, root: u64, child: Ticket) -> Option<i64> {
        let mut budget = None;
        let mut ticket = child;
        loop {
            let group = self.groups.get(&ticket.0);
            budget = earliest(budget, group.and_then(|group| group.deadline));
            if ticket.0 == root {
                let joins = self.timed.iter();
                let joins = joins.filter(|wait| wait.target == Some(ticket));
                let join = joins.map(|wait| wait.deadline).min();
                budget = earliest(earliest(budget, join), self.budget);
                // A deadline still reaches a child that is older than the
                // release which its owner is in.
                let older = self
                    .actor
                    .kept
                    .shield
                    .is_some_and(|since| since.is_older(root));
                let older = older && !self.scopes[&root].shielded(ticket.1);
                return earliest(budget, self.actor.suspended.filter(|_| older));
            }
            if self.scopes[&ticket.0].shielded(ticket.1) {
                return budget;
            }
            match group.and_then(|group| group.owner) {
                Some(owner) => ticket = owner,
                None => return budget,
            }
        }
    }

    /// Whether this timer is not due yet.
    pub(super) fn pending(&self, timer: u64) -> bool {
        self.timers.contains_key(&timer)
    }

    /// The sockets of these timers are ready.
    pub(super) fn wake_sockets(&mut self, timers: impl IntoIterator<Item = u64>) {
        self.woken.extend(timers);
    }

    fn start_timer(&mut self, end: i64) -> u64 {
        let timer = self.next_timer;
        self.next_timer += 1;
        self.timers.insert(timer, end);
        timer
    }

    /// The scope that the running task owns or is in.
    pub(super) fn current(&self) -> Option<u64> {
        self.owned().or(self.actor.running.map(|ticket| ticket.0))
    }

    /// Whether the running task owns no scope, and is an item of a group or a
    /// child of an owner that waits with a deadline or for a socket. So does a
    /// serve loop, which yields each time: a sibling on top of it that never
    /// waits would never return to it.
    fn steps_aside(&self) -> bool {
        self.actor.owned.is_empty()
            && self.actor.running.is_some_and(|Ticket(scope, _)| {
                self.actor.kept.intake.is_some()
                    || self.groups.contains_key(&scope)
                    || self.timed.iter().any(|wait| wait.scope == scope)
                    || self.at_sockets.contains(&scope)
            })
    }

    /// End a scope early because its owner stopped.
    fn stop(&mut self, id: u64, stop: Stop) {
        match stop {
            Stop::Failed(report) => self.scope(id).owner_failed(Fault::Report(report)),
            Stop::Cancelled => {}
        }
        // If the scope had failed before, a release may have started more
        // children since.
        self.scope(id).cancel_all();
    }

    /// The running task and the tasks that wait for it, innermost first, as far
    /// as cancelling one stops the current operation.
    fn ancestors(&self) -> impl Iterator<Item = Ticket> + '_ {
        let first = self.actor.running;
        let first = first.filter(|_| self.actor.kept.shield.is_none());
        std::iter::successors(first, |Ticket(scope, slot)| {
            if self.scopes[scope].shielded(*slot) {
                return None;
            }
            self.parents.get(scope).copied()
        })
    }

    /// What cancelling a task does while it is parked with this.
    fn guard(&self, kept: &Kept) -> Guard {
        let group = kept.group.and_then(|(id, _)| self.groups.get(&id));
        if kept.releasing() {
            Guard::Releasing
        } else if !kept.brackets.is_empty() || group.is_some_and(|group| group.brackets) {
            Guard::Open
        } else {
            Guard::None
        }
    }

    /// Whether the running task or a task that waits for it was cancelled, or a
    /// request to stop has ended the intake that it runs.
    fn running_cancelled(&self) -> bool {
        self.actor.cancelled
            || self.stopped && brackets::hooks().is_some_and(|hooks| (hooks.stopped)(self))
            || self.ancestors().any(|Ticket(scope, slot)| {
                let group = self.groups.get(&scope);
                self.scopes[&scope].cancelled(slot) || group.is_some_and(|group| group.expired)
            })
    }

    /// The earliest `joinUntil` around the running task that ends before this
    /// wait does. A wait without an end is `None`. With equal deadlines the
    /// outer one comes first.
    fn enclosing_join(&self, until: Option<i64>) -> Option<(usize, i64)> {
        let mut first: Option<(usize, i64)> = None;
        for (index, wait) in self.timed.iter().enumerate() {
            let around = |target| self.ancestors().any(|ticket| ticket == target);
            if wait.target.is_some_and(around)
                && until.is_none_or(|until| wait.deadline < until)
                && first.is_none_or(|(_, deadline)| wait.deadline < deadline)
            {
                first = Some((index, wait.deadline));
            }
        }
        first
    }

    /// Cancel the child of this `joinUntil`, around which the running task is.
    fn expire_join(&mut self, index: usize) -> Stop {
        let wait = &mut self.timed[index];
        wait.expired = true;
        let Ticket(scope, slot) = wait.target.expect("a timed join");
        self.scope(scope).request_cancel(slot);
        Stop::Cancelled
    }

    /// The table of serve loops, if the program has begun one.
    fn loops(&self) -> Option<&'static loops::Loops> {
        // SAFETY: it is never freed. Its functions do not change.
        self.loops.map(|loops| unsafe { loops.as_ref() })
    }

    fn check_running(&self) -> Result<(), Stop> {
        if self.running_cancelled() {
            Err(Stop::Cancelled)
        } else {
            Ok(())
        }
    }

    fn cancelled(&self) -> bool {
        self.running_cancelled()
            || self
                .owned()
                .filter(|scope| {
                    !(self.actor.kept.shield).is_some_and(|since| since.is_older(*scope))
                })
                .is_some_and(|scope| self.scopes[&scope].failed())
    }

    fn check_cancelled(&self) -> Result<(), Stop> {
        if self.cancelled() {
            Err(Stop::Cancelled)
        } else {
            Ok(())
        }
    }

    /// The scopes whose tasks a wait in `root` may run: itself, and the groups
    /// below it whose owners step aside. Scopes are numbered from the outermost.
    fn below(&self, root: u64) -> Vec<u64> {
        if self.groups.get(&root).is_some_and(Group::stopped) {
            return Vec::new();
        }
        let mut scopes = vec![root];
        for (&id, group) in self.groups.range(root..) {
            if group.stopped() {
                continue;
            }
            let below = |owner: &Ticket| scopes.binary_search(&owner.0).is_ok();
            let Some(Ticket(scope, slot)) = group.owner.filter(below) else {
                continue;
            };
            // A cancelled caller is drained before anything else runs, unless
            // a task of its group is on the call stack.
            let caller = self.scopes[&scope].suspended(slot);
            assert!(
                caller.is_none_or(|job| job.kept.group.is_some_and(|(open, _)| open == id)),
                "the caller of a group waits for it while its tasks run"
            );
            scopes.push(id);
        }
        scopes
    }

    /// Take the next task that a wait in `root` may run. Scopes take turns,
    /// from the first one after the one that ran last.
    /// Inlined into `turn`, this took 8 KB: the copy of the job fell into bits.
    #[inline(never)]
    fn next(&mut self, root: u64) -> Option<(u64, (usize, Path, Job))> {
        let mut scopes = self.below(root);
        let after = self
            .last
            .map_or(0, |last| scopes.partition_point(|&id| id <= last));
        scopes.rotate_left(after);
        let found = scopes
            .into_iter()
            .find_map(|id| Some((id, self.scope(id).next()?)))?;
        self.last = Some(found.0);
        Some(found)
    }

    /// Open a scope of the running task.
    fn open(&mut self, scope: impl FnOnce(u64, Path) -> Scope<Job, Block>) -> u64 {
        let id = self.next_scope;
        self.next_scope += 1;
        if let Some(parent) = self.actor.running {
            self.parents.insert(id, parent);
        }
        let scope = scope(id, self.actor.path.clone());
        self.scopes.insert(id, scope);
        id
    }

    /// Start a child of the running task. Its number is new in the whole run,
    /// so that a ticket is one word.
    fn spawn(&mut self, id: u64, job: Job) -> Result<Ticket, Fault> {
        let next = self.next_ticket;
        self.scope(id).number_from(next);
        let ticket = self.start(id, job)?;
        self.next_ticket = ticket.1 + 1;
        Ok(ticket)
    }

    fn start(&mut self, id: u64, job: Job) -> Result<Ticket, Fault> {
        let path = self.actor.path.child(self.actor.kept.next_child);
        let path = path.ok_or(Fault::Check(Op::TOO_DEEP))?;
        self.actor.kept.next_child += 1;
        let ticket = self.scope(id).spawn(path, job)?;
        if let Some(since) = self.actor.kept.shield {
            let releases = self.actor.kept.releases as usize;
            self.scope(id)
                .shield(ticket.1, releases, since.is_older(id));
        }
        if let Some(intake) = self.actor.kept.intake {
            self.scope(id).start_in(ticket.1, Some(intake.get()));
        }
        Ok(ticket)
    }

    /// Find a result of a group to collect, or else an item to start.
    fn step(&mut self, id: u64) -> Result<Step, Fault> {
        let path = self.actor.path.clone();
        let scope = self.scopes.get_mut(&id).expect("an open scope");
        let group = self.groups.get_mut(&id).expect("an open group");
        if group.ended {
            for (at, &(item, ticket)) in group.active.iter().enumerate() {
                if let Some(result) = scope.join(&path, ticket)? {
                    group.active.remove(at);
                    group.result = result;
                    return Ok(match group.result {
                        Some(_) => Step::Collect(item),
                        None => Step::Leave(ticket),
                    });
                }
            }
            group.ended = false;
        }
        if group.active.len() < group.limit && group.next < group.count {
            return Ok(Step::Start(group.next));
        }
        Ok(if group.active.is_empty() {
            Step::Finish
        } else {
            Step::Wait
        })
    }

    fn scope(&mut self, id: u64) -> &mut Scope<Job, Block> {
        self.scopes.get_mut(&id).expect("an open scope")
    }

    fn wake(&mut self, scope: u64) {
        let channels = &self.channels;
        let ready = |wait: Wait| {
            channels
                .get(&wait.channel)
                .is_some_and(|channel| ready(&channel.fifo, wait))
        };
        self.scopes
            .get_mut(&scope)
            .expect("an open scope")
            .wake(ready);
    }

    /// Wake every task whose timer is due, except later than `limit`, or whose
    /// socket is ready: by their position in each scope, and behind those that
    /// are ready. Then wake the owners of groups whose deadlines are due. Return
    /// the next time to look, up to the limit.
    fn wake_due(&mut self, now: i64, limit: Option<i64>) -> Option<i64> {
        let mut next = limit;
        let mut due = |end: i64| {
            if limit.is_some_and(|limit| end > limit) {
                return false;
            }
            if end > now {
                next = Some(next.map_or(end, |next| next.min(end)));
            }
            end <= now
        };
        let mut arrived = Vec::new();
        let woken = std::mem::take(&mut self.woken);
        self.timers.retain(|&timer, &mut end| {
            let due = due(end) || woken.contains(&timer);
            if due {
                arrived.push(timer);
            }
            !due
        });
        let mut owners = Vec::new();
        for (&id, group) in self.groups.iter_mut().filter(|(_, group)| group.timed()) {
            if group.deadline.is_some_and(&mut due) {
                group.expired = true;
                owners.extend(group.owner.map(|owner| (id, owner)));
            }
        }
        for scope in self.scopes.values_mut() {
            scope.wake_timers(&arrived);
        }
        for (id, Ticket(scope, slot)) in owners {
            self.scope(scope).wake_group(slot, id);
        }
        next
    }

    /// Nothing can receive what a finished receiver left in its channels.
    fn receiver_exit(&mut self, ticket: Ticket) {
        if let Some(loops) = self.loops() {
            (loops.closing)(self, loops::Closed::By(ticket));
        }
        let channels = self.channels.values_mut();
        for channel in channels.filter(|channel| channel.receiver == Some(ticket)) {
            drop(channel.fifo.close_receive());
        }
    }
}

/// What the owner of a group does next.
enum Step {
    Start(u64),
    Collect(u64),
    Wait,
    Finish,
    /// This item failed or was cancelled, so the group is cancelled too.
    Leave(Ticket),
}

/// The first failure, with the others attached.
fn combined(failures: impl IntoIterator<Item = Report>) -> Option<Report> {
    let mut failures = failures.into_iter();
    let mut first = failures.next()?;
    first.cleanup.extend(failures);
    Some(first)
}

fn earliest(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    a.into_iter().chain(b).min()
}

fn ended(timed_out: bool, tied: bool) -> u64 {
    u64::from(timed_out) * Op::TIMED_OUT + u64::from(tied) * Op::TIED
}

fn ready(fifo: &Fifo<Block>, wait: Wait) -> bool {
    if wait.send {
        fifo.send_ready()
    } else {
        fifo.receive_ready()
    }
}

/// The ticket for a task in the scope that uses it.
fn ticket(scope: u64, word: u64) -> Ticket {
    Ticket(scope, word as usize)
}

/// Another task may run inside a call, and it calls the same invocation. Every
/// borrow of the invocation therefore ends before a switch.
#[derive(Clone, Copy)]
pub(super) struct Runtime(pub(super) *mut Invocation);

impl Runtime {
    fn with<T>(self, call: impl FnOnce(&mut Tasks) -> T) -> T {
        // SAFETY: the invocation outlives every task, one of which runs at a
        // time, and `call` does not switch.
        call(unsafe { &mut (*self.0).tasks })
    }

    /// Use the sockets of a program that has any.
    fn sockets<T>(self, call: impl FnOnce(&mut Sockets) -> T) -> Option<T> {
        // SAFETY: as for `with`. Nothing that closes a socket runs the program.
        unsafe { &mut (*self.0).network }.as_mut().map(call)
    }

    fn check(self, site: usize, message: &'static str) -> Stop {
        Stop::Failed(self.report(site, message))
    }

    /// The diagnostic of a check, which the compiler wrote for this step.
    fn report(self, site: usize, message: &'static str) -> Report {
        let found = self.diagnostic(site, message);
        found.map_or_else(Report::protocol, Report::check)
    }

    fn diagnostic(self, site: usize, message: &'static str) -> Option<Diagnostic<'static>> {
        let site = unsafe { &(*self.0).metadata.sites }.get(site)?.as_ref()?;
        let at = site
            .op
            .task_checks()
            .iter()
            .position(|&(_, text)| text == message)?;
        site.checks.get(at).copied()
    }

    fn fault(self, site: usize) -> impl Fn(Fault) -> Stop {
        move |fault| match fault {
            Fault::Check(message) => self.check(site, message),
            Fault::Report(report) => Stop::Failed(report),
        }
    }

    fn owned(self, site: usize) -> Result<u64, Stop> {
        let scope = self.with(|tasks| tasks.owned());
        scope.ok_or_else(|| self.check(site, Op::NOT_OWNED))
    }

    /// Look for a request to stop the program. A wait begins here, or has ended
    /// without a result: in the intake of a serve loop, such a request ends it.
    fn see_stop(self) {
        if let Some(hooks) = brackets::hooks() {
            (hooks.see_stop)(self);
        }
    }

    /// Say which signals end the wait that comes next. Other tasks wait at the
    /// same time if it is `shared`.
    pub(super) fn begin_wait(self, shared: bool) {
        if let Some(hooks) = brackets::hooks() {
            (hooks.begin_wait)(self, shared);
        }
    }

    /// The child was cancelled, which is an answer unless a stop did it.
    #[inline(never)]
    fn end_join(self, ticket: Ticket) -> Result<(), Stop> {
        self.with(|tasks| match tasks.loops() {
            Some(loops) => (loops.end_join)(tasks, ticket),
            None => Ok(()),
        })
    }

    /// The channel has no message, or no receiver for the one of a sender that
    /// has `waited` or not. That is an answer unless a stop closed it.
    #[inline(never)]
    fn end_channel(self, channel: u64, waited: Option<bool>) -> Result<(), Stop> {
        self.with(|tasks| match tasks.loops() {
            Some(loops) => (loops.end_channel)(tasks, channel, waited),
            None => Ok(()),
        })
    }

    /// Say whether the task that closes a channel does so because of a stop.
    #[inline(never)]
    fn closing(self, channel: u64) {
        self.with(|tasks| {
            if let Some(loops) = tasks.loops() {
                (loops.closing)(tasks, loops::Closed::One(channel));
            }
        });
    }

    /// Cancel the current operation if a signal does that. This belongs where a
    /// task can be cancelled, never between two waits.
    pub(super) fn notice_stop(self) -> Result<(), Stop> {
        self.see_stop();
        self.with(|tasks| tasks.check_running())
    }

    /// Run a wait outside all tasks, which a signal can end.
    fn interruptible<T>(self, wait: impl FnOnce() -> T) -> Result<T, Stop> {
        self.notice_stop()?;
        self.begin_wait(false);
        let result = wait();
        self.notice_stop()?;
        Ok(result)
    }

    /// The same in any task, for a read that holds up all of them and says whether
    /// it has its result. If so, a request to stop does not end the intake that it
    /// is part of, so that the result is not lost.
    fn interruptible_read(self, read: impl FnOnce() -> bool) -> Result<(), Stop> {
        self.notice_stop()?;
        self.begin_wait(false);
        let complete = read();
        let before = self.goes_on(complete);
        let ended = self.notice_stop();
        self.with(|tasks| tasks.actor.kept.goes_on = before);
        ended
    }

    /// Wake the tasks whose timers are due. If none below this wait is ready
    /// then, wait for the clock as `idle` says, but not past `until`. A task
    /// stops here when a `joinUntil` around it has reached its deadline.
    ///
    /// Return whether children were cancelled that are older than the release
    /// which their owner is in, because a join may then have its answer.
    fn admit(self, root: u64, idle: Idle, until: Option<i64>, site: usize) -> Result<bool, Stop> {
        match brackets::hooks() {
            Some(hooks) => (hooks.admit)(self, root, idle, until, site),
            None => self.admit_due(root, idle, until, site).map(|()| false),
        }
    }

    fn admit_due(self, root: u64, idle: Idle, until: Option<i64>, site: usize) -> Result<(), Stop> {
        // SAFETY: neither call switches.
        let now = || unsafe { (*self.0).now(site) }.map_err(Stop::Failed);
        let wait = |time| unsafe { (*self.0).wait_until(site, time) }.map_err(Stop::Failed);
        // A signal comes before the end of a join, also at the same moment.
        self.notice_stop()?;
        let join = self.with(|tasks| tasks.enclosing_join(until));
        if let Some((index, deadline)) = join
            && now()? >= deadline
        {
            return Err(self.with(|tasks| tasks.expire_join(index)));
        }
        let limit = join.map(|(_, deadline)| deadline).or(until);
        // If some task can always run, look at the sockets now and then.
        if self.sockets(|network| network.count_turn()) == Some(true) {
            wait(now()?)?;
        }
        loop {
            // A program that never sleeps and has no deadline never reads the
            // clock here.
            let pending = self
                .with(|tasks| !tasks.timers.is_empty() || tasks.groups.values().any(Group::timed));
            if idle != Idle::Limit && !pending {
                // A stop can have cancelled the last task that slept.
                let stopped = self.with(|tasks| tasks.stopped);
                return if stopped {
                    self.with(|tasks| tasks.check_running())
                } else {
                    Ok(())
                };
            }
            let now = now()?;
            let next = self.with(|tasks| {
                let timed = |id| tasks.groups.get(id).is_some_and(Group::timed);
                let waits = match idle {
                    Idle::Return => false,
                    Idle::NextTimer => (tasks.below(root).iter())
                        .any(|id| tasks.scopes[id].sleeping() || timed(id)),
                    Idle::Limit | Idle::Timer(_) => true,
                };
                let next = tasks.wake_due(now, limit);
                tasks.check_running()?;
                if matches!(idle, Idle::Timer(timer) if !tasks.pending(timer)) {
                    return Ok(None);
                }
                let scopes = tasks.below(root);
                let ready = scopes.iter().any(|id| tasks.scopes[id].has_runnable());
                let next = next.filter(|_| waits && !ready && !scopes.is_empty());
                match (next, join) {
                    (Some(next), Some((index, _))) if next <= now => Err(tasks.expire_join(index)),
                    _ => Ok(next.filter(|&next| next > now)),
                }
            })?;
            let Some(next) = next else { return Ok(()) };
            self.begin_wait(true);
            let waited = wait(next);
            self.see_stop();
            waited?;
        }
    }

    /// Run the next ready task that a wait in this scope may run, until it
    /// waits or ends. See [`Self::admit`] for a scope without one.
    fn turn(self, root: u64, idle: Idle, until: Option<i64>, site: usize) -> Result<bool, Stop> {
        if let Some(hooks) = brackets::hooks() {
            (hooks.settle)(self);
        }
        if self.admit(root, idle, until, site)? {
            return Ok(true);
        }
        let Some((id, (slot, path, job))) = self.with(|tasks| tasks.next(root)) else {
            return Ok(false);
        };
        let Job {
            site,
            rights,
            kept,
            state,
        } = job;
        let started = match state {
            Progress::Suspended(started) => started,
            Progress::Fresh(body, captures) => match self.stack(site) {
                Ok(stack) => {
                    let run = move |yielder: &Yielder<(), ()>, ()| {
                        self.with(|tasks| tasks.actor.yielder = yielder);
                        self.body(body, captures)
                    };
                    Started {
                        limit: stack.limit().get(),
                        body: Coroutine::with_stack(stack, run),
                        yielder: ptr::null(),
                    }
                }
                Err(report) => {
                    self.finish(Ticket(id, slot), Err(report));
                    return Ok(true);
                }
            },
        };
        let shielded = kept.shield.is_some();
        let mut actor = Actor {
            path,
            kept,
            rights,
            running: Some(Ticket(id, slot)),
            yielder: started.yielder,
            ..Actor::default()
        };
        let outer = self.with(|tasks| {
            let stuck = tasks.stuck.take_if(|stuck| *stuck == Ticket(id, slot));
            actor.stuck = stuck.is_some();
            let mut budget = tasks.child_budget(root, Ticket(id, slot));
            if shielded {
                actor.suspended = budget.take();
            }
            std::mem::replace(&mut tasks.budget, budget)
        });
        let (left, ended) = self.resume(site, started, actor);
        self.with(|tasks| tasks.budget = outer);
        match ended {
            Err(started) => {
                let job = Job {
                    site,
                    rights,
                    kept: left.kept,
                    state: Progress::Suspended(started),
                };
                self.with(|tasks| {
                    let guard = tasks.guard(&job.kept);
                    let on_stop = match tasks.loops {
                        Some(_) => job.kept.on_stop(),
                        None => OnStop::default(),
                    };
                    let scope = tasks.scope(id);
                    scope.guard(slot, guard, on_stop);
                    match left.park.expect("a suspended task names what it waits for") {
                        Park::Channel(wait) => scope.park(slot, job, wait),
                        Park::Yield => scope.yield_ready(slot, job),
                        Park::Sleep(timer) => scope.sleep(slot, job, timer),
                        Park::Group(group) => scope.park_group(slot, job, group),
                    }
                });
            }
            Ok(outcome) => {
                self.sockets(|network| network.close_task(&left.path));
                self.finish(Ticket(id, slot), outcome);
            }
        }
        Ok(true)
    }

    /// Sleep in a task or in the owner of a scope. The owner runs its children
    /// meanwhile, and goes on before any that is ready when its time comes.
    fn sleep(self, site: usize, time: i64) -> Result<(), Stop> {
        // SAFETY: neither call switches.
        let end = unsafe { (*self.0).sleep_end(site, time) }.map_err(Stop::Failed)?;
        let Some(scope) = self.with(|tasks| tasks.owned()) else {
            let timer = self.with(|tasks| tasks.start_timer(end));
            self.suspend(Park::Sleep(timer))?;
            return self.with(|tasks| tasks.check_cancelled());
        };
        loop {
            // A child can work past the end of this wait.
            self.admit(scope, Idle::Return, Some(end), site)?;
            if unsafe { (*self.0).now(site) }.map_err(Stop::Failed)? >= end {
                return Ok(());
            }
            if self.turn(scope, Idle::Return, Some(end), site)? {
                self.with(|tasks| tasks.check_cancelled())?;
            } else {
                self.admit(scope, Idle::Limit, Some(end), site)?;
            }
        }
    }

    /// Wait until a socket is ready or its operation gives up. A child parks,
    /// and the owner of a scope runs its children meanwhile. Without tasks, the
    /// wait blocks the program.
    pub(super) fn wait_for_socket(self, site: usize, wait: Waiting) -> Result<(), Stop> {
        let Some(scope) = self.with(|tasks| tasks.current()) else {
            if Sockets::sends(&wait) {
                Sockets::block(wait);
                return Ok(());
            }
            return self.interruptible(|| Sockets::block(wait));
        };
        // SAFETY: this does not switch.
        let end = unsafe { (*self.0).time_after(site, Sockets::left(&wait)) };
        let end = end.map_err(Stop::Failed)?;
        let timer = self.with(|tasks| tasks.start_timer(end));
        let sends = Sockets::sends(&wait);
        self.sockets(|network| network.watch(timer, wait));
        // The first request to stop does not end a write that has begun.
        let goes_on = self.goes_on(sends);
        if self.with(|tasks| tasks.owned()).is_some() {
            self.with(|tasks| tasks.at_sockets.push(scope));
            let waited = self.run_until(scope, timer, end, site);
            self.with(|tasks| {
                tasks.at_sockets.pop();
                tasks.timers.remove(&timer);
                tasks.actor.kept.goes_on = goes_on;
            });
            waited?;
        } else {
            let resumed = self.suspend(Park::Sleep(timer));
            self.with(|tasks| tasks.actor.kept.goes_on = goes_on);
            resumed?;
        }
        self.with(|tasks| tasks.check_cancelled())
    }

    /// Whether a request to stop spared the waits of the task before. If
    /// `also`, it does from now on.
    fn goes_on(self, also: bool) -> bool {
        self.with(|tasks| {
            let before = tasks.actor.kept.goes_on;
            tasks.actor.kept.goes_on |= also;
            before
        })
    }

    /// Run the children of `scope` until `timer` is due at `end`, or earlier
    /// because of its socket.
    fn run_until(self, scope: u64, timer: u64, end: i64, site: usize) -> Result<(), Stop> {
        loop {
            self.admit(scope, Idle::Return, Some(end), site)?;
            if !self.with(|tasks| tasks.pending(timer)) {
                return Ok(());
            }
            if self.turn(scope, Idle::Return, Some(end), site)? {
                self.with(|tasks| tasks.check_cancelled())?;
            } else {
                self.admit(scope, Idle::Timer(timer), Some(end), site)?;
            }
        }
    }

    /// Compare the clock with a deadline.
    fn sample(self, site: usize, deadline: i64) -> Result<Ordering, Stop> {
        // SAFETY: this does not switch.
        unsafe { (*self.0).sample(site, deadline) }.map_err(Stop::Failed)
    }

    /// Wait for a child or a message until a deadline, and return how that
    /// ended. A child that is late is cancelled.
    fn until(self, op: Op, site: usize, word: u64, deadline: i64) -> Result<u64, Stop> {
        let id = self.owned(site)?;
        let channel = (op != Op::JoinUntil).then_some(word);
        if let Some(channel) = channel {
            let own = self.with(|tasks| {
                let channel = tasks.channels.get(&channel);
                channel.is_some_and(|channel| channel.scope == id && channel.receiver.is_none())
            });
            if !own {
                return Err(self.check(site, Op::OWN_RECEIVER));
            }
        }
        self.with(|tasks| tasks.taken.clear());
        let mut time = self.sample(site, deadline)?;
        if op == Op::DrainUntil {
            self.closing(word);
            self.fifo(id, word, Fifo::close_send);
            let pending = || self.with(|tasks| tasks.channels[&word].fifo.pending());
            while time.is_lt() && pending() {
                if let Receive::Value(value) = self.fifo(id, word, Fifo::receive) {
                    self.with(|tasks| tasks.taken.push_back(value));
                }
                time = self.sample(site, deadline)?;
            }
            let left = pending();
            self.fifo(id, word, |fifo| drop(fifo.close_receive()));
            return Ok(ended(left, left && time.is_eq()));
        }
        let mut expired = false;
        loop {
            let ready = match channel {
                Some(channel) => {
                    self.with(|tasks| Ok(tasks.channels[&channel].fifo.receive_ready()))
                }
                None => self.with(|tasks| {
                    let path = tasks.actor.path.clone();
                    tasks.scope(id).join_ready(&path, ticket(id, word))
                }),
            };
            let ready = ready.map_err(self.fault(site))?;
            if ready || !time.is_lt() {
                let winner = ready && !expired && !time.is_gt();
                let value = match channel {
                    None => {
                        // An expired child looks finished, but was not dropped.
                        let stopped = if ready && !expired {
                            Ok(())
                        } else {
                            self.cancel(site, id, ticket(id, word))
                        };
                        let value = self.with(|tasks| {
                            let path = tasks.actor.path.clone();
                            tasks.scope(id).settle(&path, ticket(id, word))
                        });
                        let value = value.map_err(self.fault(site))?;
                        stopped?;
                        if value.is_none() && !expired {
                            self.end_join(ticket(id, word))?;
                        }
                        value.filter(|_| winner)
                    }
                    Some(channel) if winner => match self.fifo(id, channel, Fifo::receive) {
                        Receive::Value(value) => Some(value),
                        _ => {
                            self.end_channel(channel, None)?;
                            None
                        }
                    },
                    Some(_) => None,
                };
                self.with(|tasks| tasks.taken.extend(value));
                return Ok(ended(!winner, winner && time.is_eq()));
            }
            self.with(|tasks| {
                tasks.timed.push(TimedWait {
                    scope: id,
                    target: channel.is_none().then(|| ticket(id, word)),
                    deadline,
                    expired: false,
                });
            });
            let ran = self.turn(id, Idle::Limit, Some(deadline), site);
            expired |= self.with(|tasks| tasks.timed.pop().expect("this wait").expired);
            ran?;
            self.with(|tasks| tasks.check_cancelled())?;
            time = self.sample(site, deadline)?;
        }
    }

    /// Cancel a child and run what it still has to do.
    fn cancel(self, site: usize, id: u64, ticket: Ticket) -> Result<(), Stop> {
        self.with(|tasks| {
            let path = tasks.actor.path.clone();
            tasks.scope(id).cancel(&path, ticket)
        })
        .map_err(self.fault(site))?;
        self.with(|tasks| {
            // A task that still has something to release can use its receivers.
            if !tasks.scope(id).unwinding(ticket.1) {
                tasks.receiver_exit(ticket);
            }
        });
        let failures = self.drain(id);
        self.with(|tasks| tasks.wake(id));
        combined(failures).map_or(Ok(()), |failure| Err(Stop::Failed(failure)))
    }

    fn finish(self, ticket: Ticket, outcome: Ended) {
        let Ticket(id, slot) = ticket;
        self.with(|tasks| {
            tasks.receiver_exit(ticket);
            let outcome = outcome.map_err(Fault::Report);
            tasks.scope(id).complete(slot, outcome);
        });
        let failures = self.drain(id);
        self.with(|tasks| {
            for failure in failures {
                tasks.scope(id).cleanup_failed(Fault::Report(failure));
            }
            tasks.wake(id);
            if let Some(group) = tasks.groups.get_mut(&id) {
                group.ended = true;
                if let Some(Ticket(scope, slot)) = group.owner {
                    tasks.scope(scope).wake_group(slot, id);
                }
            }
        });
    }

    fn stack(self, site: usize) -> Result<Memory, Report> {
        let new = self.with(|tasks| {
            if let Some(spare) = tasks.stacks.pop() {
                return Some(spare);
            }
            // The process may be out of mappings or address space. Without room
            // for the reserve there is none for a stack either.
            tasks.reserve = tasks.reserve.take().or_else(Memory::reserve);
            let new = tasks.reserve.as_ref().and_then(|_| Memory::new());
            if new.is_none() {
                tasks.crowded = true;
                if let Some(reserve) = tasks.reserve.take() {
                    reserve.unmap();
                }
            }
            new
        });
        new.ok_or_else(|| self.report(site, Op::NO_STACK))
    }

    /// Switch to a task until it waits or ends.
    fn resume(
        self,
        site: usize,
        mut started: Started,
        actor: Actor,
    ) -> (Actor, Result<Ended, Started>) {
        handler_stack();
        let (message, json) = self
            .diagnostic(site, Op::EXHAUSTED)
            .unwrap_or(("a task ran out of stack", ""));
        let text = if unsafe { (*self.0).json } {
            json
        } else {
            message
        };
        let caller = self.with(|tasks| {
            tasks.active += 1;
            std::mem::replace(&mut tasks.actor, actor)
        });
        let outer = [
            RUNNING.load(Relaxed),
            EXHAUSTED.load(Relaxed) as usize,
            EXHAUSTED_LEN.load(Relaxed),
        ];
        // An overflow between these stores still finds a whole message.
        EXHAUSTED_LEN.store(0, Relaxed);
        EXHAUSTED.store(text.as_ptr().cast_mut(), Relaxed);
        EXHAUSTED_LEN.store(text.len(), Relaxed);
        RUNNING.store(started.limit, Relaxed);
        let result = started.body.resume(());
        EXHAUSTED_LEN.store(0, Relaxed);
        RUNNING.store(outer[0], Relaxed);
        EXHAUSTED.store(outer[1] as *mut u8, Relaxed);
        EXHAUSTED_LEN.store(outer[2], Relaxed);
        let left = self.with(|tasks| {
            tasks.active -= 1;
            std::mem::replace(&mut tasks.actor, caller)
        });
        let ended = match result {
            CoroutineResult::Yield(()) => {
                started.yielder = left.yielder;
                Err(started)
            }
            CoroutineResult::Return(outcome) => {
                let stack = started.body.into_stack();
                self.with(|tasks| {
                    if tasks.crowded {
                        stack.unmap();
                    } else {
                        tasks.stacks.push(stack);
                    }
                });
                Ok(outcome)
            }
        };
        (left, ended)
    }

    /// The whole life of a task on its own stack.
    fn body(self, body: u64, captures: Block) -> Ended {
        // A request to stop can cancel a task that has not begun.
        if self.with(|tasks| tasks.loops.is_some() && tasks.running_cancelled()) {
            return Ok(None);
        }
        let stop = match self.call(body, captures) {
            Ok(value) => return Ok(Some(value)),
            Err(stop) => stop,
        };
        match self.unwind(stop, Floor::default()) {
            Stop::Cancelled => Ok(None),
            Stop::Failed(report) => Err(report),
        }
    }

    /// Run a function of the program with the values that it captured.
    fn call(self, body: u64, captures: Block) -> Result<Block, Stop> {
        self.call_with(body, &captures)
    }

    /// The same if the function may run again with them.
    fn call_with(self, body: u64, captures: &Block) -> Result<Block, Stop> {
        let context = unsafe { &raw const (*self.0).context } as u64;
        let [address, count] = captures.handle();
        let args = [body, context, address, count];
        let mut value = [0; 2];
        let mut failure = [0; FAILURE_WORDS];
        let status = unsafe {
            tessera_task_entry_v1(args.as_ptr(), value.as_mut_ptr(), failure.as_mut_ptr())
        };
        match status {
            0 | 2 => (unsafe { Block::admit(0, false, value) })
                .ok_or_else(|| Stop::Failed(Report::protocol())),
            1 => Err(unsafe { (*self.0).stopped(failure) }),
            _ => Err(Stop::Failed(Report::protocol())),
        }
    }

    /// Close the group, the files and the scopes that a stopped task left open,
    /// from the innermost, until those of `floor` are left. If the body of a
    /// bracket could not begin, release first what that bracket holds.
    pub(super) fn unwind(self, mut stop: Stop, floor: Floor) -> Stop {
        if let Some(armed) = self.with(|tasks| tasks.armed.take())
            && let Some(hooks) = brackets::hooks()
        {
            stop = (hooks.release)(self, armed, stop);
        }
        if let Some((id, site)) = self.with(|tasks| tasks.actor.kept.group) {
            self.with(|tasks| tasks.stop(id, stop));
            stop = match self.close_group(id, site) {
                Err(stop) => stop,
                Ok(()) => Stop::Cancelled,
            };
        }
        loop {
            if let Some(file) = self.with(|tasks| tasks.abandoned(floor)) {
                // SAFETY: as for `with`. Closing a file does not run the program.
                stop = abandon_file(file, unsafe { &(*self.0).metadata.sites }, stop);
                continue;
            }
            let scope = |tasks: &mut Tasks| tasks.actor.owned.get(floor.scopes..)?.last().copied();
            let Some((_, site)) = self.with(scope) else {
                return stop;
            };
            stop = match self.close(site, Some(stop)) {
                Err(stop) => stop,
                Ok(()) => unreachable!("a stopped scope stays stopped"),
            };
        }
    }

    /// Run the children of a scope or a group until none is left. Return the
    /// failures that cancelled children left, and whether the owner was cancelled
    /// meanwhile, as by a deadline.
    fn finish_children(self, id: u64, site: usize) -> (Vec<Report>, bool) {
        if let Some(hooks) = brackets::hooks() {
            return (hooks.finish_children)(self, id, site);
        }
        let mut cancelled = false;
        // A cancelled child may wait for a group. Close that group before the
        // next turn, which would run its tasks.
        let mut failures = self.drain(id);
        while self.with(|tasks| tasks.scope(id).unfinished()) {
            let stop = match self.turn(id, Idle::NextTimer, None, site) {
                Ok(true) => continue,
                Ok(false) => self.check(site, Op::DEADLOCK),
                Err(stop) => stop,
            };
            cancelled |= matches!(stop, Stop::Cancelled);
            self.with(|tasks| tasks.stop(id, stop));
            failures.extend(self.drain(id));
        }
        (failures, cancelled)
    }

    /// Run every child of the innermost scope to its end and close it.
    fn close(self, site: usize, stop: Option<Stop>) -> Result<(), Stop> {
        let id = self.owned(site)?;
        let stopped = stop.is_some();
        if let Some(stop) = stop {
            self.with(|tasks| tasks.stop(id, stop));
        }
        let (failures, cancelled) = self.finish_children(id, site);
        let (scope, channels) = self.with(|tasks| {
            tasks.parents.remove(&id);
            let mut closed = Vec::new();
            let open = std::mem::take(&mut tasks.channels);
            for (number, channel) in open {
                if channel.scope == id {
                    closed.push(channel);
                } else {
                    tasks.channels.insert(number, channel);
                }
            }
            tasks.actor.owned.pop();
            tasks.active -= 1;
            (tasks.scopes.remove(&id), closed)
        });
        drop(channels);
        self.sockets(|network| network.close_scope(id));
        self.settle(site, scope, failures)?;
        if stopped || cancelled {
            Err(Stop::Cancelled)
        } else {
            Ok(())
        }
    }

    /// Close a group, whose tasks have ended or are cancelled.
    fn close_group(self, id: u64, site: usize) -> Result<(), Stop> {
        let (failures, cancelled) = match brackets::hooks() {
            Some(hooks) => (hooks.finish_group)(self, id, site),
            None => self.finish_children(id, site),
        };
        let (scope, group) = self.with(|tasks| {
            tasks.parents.remove(&id);
            tasks.actor.kept.group = None;
            (tasks.scopes.remove(&id), tasks.groups.remove(&id))
        });
        drop(group);
        self.sockets(|network| network.close_scope(id));
        self.settle(site, scope, failures)?;
        if cancelled {
            Err(Stop::Cancelled)
        } else {
            Ok(())
        }
    }

    /// The outcome of a closed scope, with the failures that its cancelled
    /// tasks left.
    fn settle(
        self,
        site: usize,
        scope: Option<Scope<Job, Block>>,
        failures: Vec<Report>,
    ) -> Result<(), Stop> {
        let ended = scope.expect("an open scope").finish();
        let first = match ended.map_err(self.fault(site)) {
            Err(Stop::Failed(report)) => Some(report),
            _ => None,
        };
        combined(first.into_iter().chain(failures)).map_or(Ok(()), |all| Err(Stop::Failed(all)))
    }

    /// Say what the owner of a group does next, waiting until there is
    /// something: `n` starts item `n - 1`, `-n` collects the result of item
    /// `n - 1`, and zero ends the group.
    fn advance(self, op: Op, site: usize) -> Result<i64, Stop> {
        let Some((id, _)) = self.with(|tasks| tasks.actor.kept.group) else {
            // Its deadline had passed before it opened.
            return match self.with(|tasks| tasks.deadline.take()) {
                Some((_, true)) if op.timed() => Ok(Op::LATE),
                _ => Err(Stop::Failed(Report::protocol())),
            };
        };
        loop {
            let look = self.with(|tasks| {
                let failed = tasks.scopes[&id].failed();
                let group = tasks.groups.get_mut(&id).expect("an open group");
                let look = std::mem::take(&mut group.look) && !failed;
                group.deadline.filter(|_| look)
            });
            if let Some(deadline) = look
                && !self.sample(site, deadline)?.is_lt()
            {
                self.with(|tasks| tasks.stop(id, Stop::Cancelled));
                self.close_group(id, site)?;
                // A signal during the last release has reached only that task.
                return self
                    .with(|tasks| tasks.check_cancelled())
                    .map(|()| Op::LATE);
            }
            let next = self.with(|tasks| tasks.step(id));
            match next.map_err(self.fault(site))? {
                Step::Start(item) => return Ok(item as i64 + 1),
                Step::Collect(item) => return Ok(-1 - item as i64),
                Step::Finish => {
                    self.close_group(id, site)?;
                    return self.with(|tasks| tasks.check_cancelled()).map(|()| 0);
                }
                Step::Leave(ticket) => {
                    self.end_join(ticket)?;
                    return Err(Stop::Cancelled);
                }
                Step::Wait => {}
            }
            if self.with(|tasks| tasks.groups[&id].owner.is_some()) {
                self.suspend(Park::Group(id))?;
            } else if !self.turn(id, Idle::NextTimer, None, site)?
                && !self.with(|tasks| tasks.groups[&id].expired)
            {
                return Err(self.check(site, Op::DEADLOCK));
            }
            self.with(|tasks| {
                tasks.groups.get_mut(&id).expect("an open group").look = true;
                tasks.check_cancelled()
            })?;
        }
    }

    /// Leave this stack until the task runs again. That fails if nothing can end
    /// the wait of a release.
    fn suspend(self, park: Park) -> Result<(), Stop> {
        let yielder = self.with(|tasks| {
            tasks.actor.park = Some(park);
            tasks.actor.yielder
        });
        // SAFETY: the yielder lives in the first frame of this stack.
        unsafe { &*yielder }.suspend(());
        brackets::hooks().map_or(Ok(()), |hooks| (hooks.resumed)(self))
    }

    /// Unwind each cancelled child that has started, and release the captured
    /// values of the others. A child may have waited for a group that had
    /// already failed. Nothing else reports that failure, so return it.
    fn drain(self, id: u64) -> Vec<Report> {
        let mut failures = Vec::new();
        let jobs = self.with(|tasks| {
            for timer in tasks.scope(id).take_cancelled_timers() {
                tasks.timers.remove(&timer);
            }
            tasks.scope(id).take_cancelled_jobs()
        });
        for (slot, path, job) in jobs {
            let ticket = Ticket(id, slot);
            if let Progress::Suspended(started) = job.state {
                let actor = Actor {
                    path,
                    kept: job.kept,
                    rights: job.rights,
                    running: Some(ticket),
                    yielder: started.yielder,
                    cancelled: true,
                    ..Actor::default()
                };
                let (left, ended) = self.resume(job.site, started, actor);
                self.sockets(|network| network.close_task(&left.path));
                let Ok(outcome) = ended else {
                    panic!("a cancelled task leaves without waiting")
                };
                failures.extend(outcome.err());
            }
            self.with(|tasks| tasks.receiver_exit(ticket));
        }
        failures
    }

    /// Wait for a channel. An owner runs its children meanwhile; any other
    /// task suspends. Return whether it had to wait.
    fn wait(self, site: usize, scope: u64, wait: Wait) -> Result<bool, Stop> {
        let mut waited = false;
        loop {
            let (ready, owner) = self.with(|tasks| {
                let fifo = &tasks.channels[&wait.channel].fifo;
                (ready(fifo, wait), !tasks.actor.owned.is_empty())
            });
            if ready {
                return Ok(waited);
            }
            waited = true;
            if !owner {
                self.suspend(Park::Channel(wait))?;
            } else if !self.turn(scope, Idle::NextTimer, None, site)? {
                return Err(self.check(site, Op::DEADLOCK));
            }
            self.with(|tasks| tasks.check_cancelled())?;
        }
    }

    /// The scope whose channel this is, if the task may use it.
    fn endpoint(self, site: usize, channel: u64) -> Result<u64, Stop> {
        let scope = self.with(|tasks| {
            let owner = tasks.channels.get(&channel)?.scope;
            tasks.current().filter(|&scope| scope == owner)
        });
        scope.ok_or_else(|| self.check(site, Op::OTHER_SCOPE))
    }

    fn fifo<T>(self, scope: u64, channel: u64, call: impl FnOnce(&mut Fifo<Block>) -> T) -> T {
        self.with(|tasks| {
            let channel = tasks.channels.get_mut(&channel).expect("a checked channel");
            let result = call(&mut channel.fifo);
            tasks.wake(scope);
            result
        })
    }

    /// Operations on words alone.
    pub(super) fn control(self, op: Op, site: usize, args: [u64; 3]) -> Result<Success, Stop> {
        let [phase, word, count] = args;
        let result = match (op, phase) {
            (Op::Scope, 0) => {
                let opened = self.with(|tasks| {
                    if tasks.active >= MAX_ACTIVE {
                        return false;
                    }
                    tasks.active += 1;
                    let id = tasks.open(Scope::new);
                    tasks.actor.owned.push((id, site));
                    true
                });
                if !opened {
                    return Err(self.check(site, Op::TOO_MANY_ACTIVE));
                }
                0
            }
            (Op::Scope, 1) => {
                self.close(site, None)?;
                // A deadline around the owner can pass while the last child
                // yields. Then only that child has noticed.
                self.with(|tasks| tasks.check_cancelled())?;
                0
            }
            (Op::Spawn, 0) => {
                self.with(|tasks| tasks.receivers.insert(word));
                0
            }
            (Op::Spawn, Op::DETACH) => {
                let id = self.owned(site)?;
                self.with(|tasks| tasks.scope(id).detach(ticket(id, word)));
                0
            }
            (Op::Cancel, 0) => {
                let id = self.owned(site)?;
                self.cancel(site, id, ticket(id, word))?;
                0
            }
            (Op::MapConcurrent | Op::MapConcurrentUntil, Op::CHECK) => {
                if !(1..=scope::MAX_CHILDREN as u64).contains(&word) {
                    return Err(self.check(site, Op::CONCURRENCY));
                }
                0
            }
            (Op::MapConcurrentUntil | Op::BothUntil, Op::DEADLINE) => {
                let deadline = word as i64;
                let late = !self.sample(site, deadline)?.is_lt();
                self.with(|tasks| tasks.deadline = Some((deadline, late)));
                0
            }
            (op, Op::HOLDS) if op.is_group() => {
                self.with(|tasks| tasks.holds = true);
                0
            }
            (op, Op::OPEN) if op.is_group() => {
                self.with(|tasks| {
                    let rights = tasks.delegated.take()?;
                    let brackets = std::mem::take(&mut tasks.holds);
                    // Another group may have left its deadline here, if there
                    // was no memory for its results.
                    let deadline = if op.timed() {
                        let (deadline, late) = tasks.deadline?;
                        if late {
                            return Some(());
                        }
                        tasks.deadline = None;
                        Some(deadline)
                    } else {
                        None
                    };
                    let id = tasks.open(Scope::new_group);
                    let group = Group {
                        owner: tasks.actor.running.filter(|_| tasks.actor.owned.is_empty()),
                        rights,
                        limit: word as usize,
                        count,
                        next: 0,
                        deadline,
                        expired: false,
                        closing: false,
                        brackets,
                        look: true,
                        active: Vec::new(),
                        ended: false,
                        result: None,
                    };
                    tasks.groups.insert(id, group);
                    tasks.actor.kept.group = Some((id, site));
                    Some(())
                })
                .ok_or_else(|| Stop::Failed(Report::protocol()))?;
                0
            }
            (op, Op::NEXT) if op.is_group() => self.advance(op, site)? as u64,
            (Op::DrainUntil, Op::DRAIN) => {
                let ended = self.until(op, site, word, count as i64)?;
                self.with(|tasks| {
                    tasks.ended = ended;
                    tasks.taken.len() as u64
                })
            }
            (Op::DrainUntil, Op::LEFT) => self.with(|tasks| tasks.taken.len()) as u64,
            (Op::DrainUntil, Op::ENDED) => self.with(|tasks| tasks.ended),
            (Op::JoinUntil | Op::ReceiveUntil, 0) => self.until(op, site, word, count as i64)?,
            // A task of a group lets the others go first, and so does one whose
            // owner has a deadline to look at.
            (Op::Yield, 0) if self.with(|tasks| tasks.steps_aside()) => {
                self.suspend(Park::Yield)?;
                self.with(|tasks| tasks.check_cancelled())?;
                0
            }
            (Op::Yield, 0) if self.with(|tasks| !tasks.active()) => {
                self.notice_stop()?;
                0
            }
            (Op::Yield, 0) => {
                if let Some(id) = self.with(|tasks| tasks.current()) {
                    if self.with(|tasks| tasks.active) >= MAX_ACTIVE {
                        return Err(self.check(site, Op::TOO_MANY_ACTIVE));
                    }
                    self.turn(id, Idle::Return, None, site)?;
                    // In an intake, this wait has ended without a result.
                    let intake = |loops: &loops::Loops| self.with(|tasks| (loops.in_intake)(tasks));
                    if self.with(|tasks| tasks.loops()).is_some_and(intake) {
                        self.see_stop();
                    }
                    self.with(|tasks| tasks.check_cancelled())?;
                }
                0
            }
            (Op::Sleep | Op::SleepUntil, 0) => {
                self.sleep(site, word as i64)?;
                0
            }
            (Op::Channel, 0) => {
                let scope = self.owned(site)?;
                let capacity = Some(word)
                    .filter(|word| (1..=MAX_CAPACITY).contains(word))
                    .and_then(|word| NonZeroUsize::new(word as usize))
                    .ok_or_else(|| self.check(site, Op::CAPACITY))?;
                self.with(|tasks| {
                    if tasks.channels.len() >= MAX_CHANNELS {
                        return None;
                    }
                    let id = tasks.next_channel;
                    tasks.next_channel += 1;
                    let channel = Channel {
                        scope,
                        receiver: None,
                        fifo: Fifo::new(capacity),
                    };
                    tasks.channels.insert(id, channel);
                    Some(id)
                })
                .ok_or_else(|| self.check(site, Op::TOO_MANY_CHANNELS))?
            }
            (Op::CloseSend, 0) => {
                let scope = self.endpoint(site, word)?;
                self.closing(word);
                self.fifo(scope, word, Fifo::close_send);
                0
            }
            (Op::CloseReceive, 0) => {
                let scope = self.endpoint(site, word)?;
                self.closing(word);
                self.fifo(scope, word, |fifo| drop(fifo.close_receive()));
                0
            }
            _ => return Err(Stop::Failed(Report::protocol())),
        };
        Ok(Success::Word(result))
    }

    /// Take a value: captured values for a new task, or a message. A closed
    /// channel returns the message with payload one.
    pub(super) fn give(
        self,
        op: Op,
        site: usize,
        word: u64,
        value: Block,
    ) -> Result<(u64, [u64; 2]), Stop> {
        match op {
            Op::Bracket => match brackets::hooks() {
                Some(hooks) => (hooks.bracket)(self, site, word, value),
                None => Err(Stop::Failed(Report::protocol())),
            },
            Op::Spawn => {
                let id = self.owned(site)?;
                let receivers = self.with(|tasks| std::mem::take(&mut tasks.receivers));
                let rights = self.with(|tasks| tasks.delegated.take());
                let Some(rights) = rights else {
                    return Err(Stop::Failed(Report::protocol()));
                };
                let job = Job::new(site, rights, word, value);
                let ticket = self
                    .with(|tasks| tasks.spawn(id, job))
                    .map_err(self.fault(site))?;
                let assigned = self.with(|tasks| {
                    receivers.into_iter().all(|receiver| {
                        let channel = tasks.channels.get_mut(&receiver);
                        let free = channel
                            .filter(|channel| channel.scope == id && channel.receiver.is_none());
                        free.map(|channel| channel.receiver = Some(ticket))
                            .is_some()
                    })
                });
                if !assigned {
                    return Err(self.check(site, Op::RECEIVER_TAKEN));
                }
                Ok((ticket.1 as u64, [0; 2]))
            }
            op if op.is_group() => {
                let started = self.with(|tasks| {
                    let (id, _) = tasks.actor.kept.group?;
                    let job = Job::new(site, tasks.groups[&id].rights, word, value);
                    Some(tasks.start(id, job).map(|ticket| {
                        let group = tasks.groups.get_mut(&id).expect("an open group");
                        group.active.push((group.next, ticket));
                        group.next += 1;
                    }))
                });
                match started {
                    Some(started) => started.map_err(self.fault(site))?,
                    None => return Err(Stop::Failed(Report::protocol())),
                }
                Ok((0, [0; 2]))
            }
            Op::Send => {
                let scope = self.endpoint(site, word)?;
                let wait = Wait {
                    channel: word,
                    send: true,
                };
                let waited = self.wait(site, scope, wait)?;
                match self.fifo(scope, word, |fifo| fifo.send(value)) {
                    Send::Committed => Ok((0, [0; 2])),
                    Send::Closed(value) => {
                        self.end_channel(word, Some(waited))?;
                        Ok((1, ManuallyDrop::new(value).handle()))
                    }
                    Send::Full(_) => unreachable!("a ready channel has room"),
                }
            }
            _ => Err(Stop::Failed(Report::protocol())),
        }
    }

    /// Return a task's result or a message with payload one. If there is none,
    /// return a zero row of the same schema, which reads as inert lanes.
    pub(super) fn take(
        self,
        op: Op,
        site: usize,
        word: u64,
        schema: u64,
    ) -> Result<(u64, [u64; 2]), Stop> {
        let value = match op {
            Op::Join => {
                let id = self.owned(site)?;
                loop {
                    let joined = self.with(|tasks| {
                        let path = tasks.actor.path.clone();
                        tasks.scope(id).join(&path, ticket(id, word))
                    });
                    if let Some(value) = joined.map_err(self.fault(site))? {
                        if value.is_none() {
                            self.end_join(ticket(id, word))?;
                        }
                        break value;
                    }
                    if !self.turn(id, Idle::NextTimer, None, site)? {
                        return Err(self.check(site, Op::DEADLOCK));
                    }
                    self.with(|tasks| tasks.check_cancelled())?;
                }
            }
            op if op.is_group() => {
                let result = self.with(|tasks| {
                    let (id, _) = tasks.actor.kept.group?;
                    tasks.groups.get_mut(&id)?.result.take()
                });
                if result.is_none() {
                    return Err(Stop::Failed(Report::protocol()));
                }
                result
            }
            op if op.timed() => self.with(|tasks| tasks.taken.pop_front()),
            Op::Receive => {
                let scope = self.endpoint(site, word)?;
                let claimed = self.with(|tasks| {
                    let caller = tasks.actor.running.filter(|ticket| ticket.0 == scope);
                    let channel = tasks.channels.get_mut(&word).expect("a checked channel");
                    let free = channel.receiver.is_none() || channel.receiver == caller;
                    if free {
                        channel.receiver = caller;
                    }
                    free
                });
                if !claimed {
                    return Err(self.check(site, Op::OTHER_RECEIVER));
                }
                let wait = Wait {
                    channel: word,
                    send: false,
                };
                self.wait(site, scope, wait)?;
                match self.fifo(scope, word, Fifo::receive) {
                    Receive::Value(value) => Some(value),
                    Receive::End => {
                        self.end_channel(word, None)?;
                        None
                    }
                    Receive::Empty => unreachable!("a ready channel has a message or an end"),
                }
            }
            _ => return Err(Stop::Failed(Report::protocol())),
        };
        let present = value.is_some().into();
        let value = value.map(|value| ManuallyDrop::new(value).handle());
        Ok((present, value.unwrap_or_else(|| super::zeroed_row(schema))))
    }

    /// How the body of a bracket ended, and its value or a zero row of the same
    /// schema.
    pub(super) fn outcome(self, schema: u64) -> [u64; 4] {
        brackets::hooks().map_or([0; 4], |hooks| (hooks.outcome)(self, schema))
    }

    /// The rights of the next task. Each must name a capability. A task cannot
    /// pass on a right that it lacks, which is not an error.
    pub(super) fn rights(self, op: Op, site: usize, rights: [u64; 2]) -> Result<Success, Stop> {
        if !op.is_group() {
            self.owned(site)?;
        }
        let rights = unsafe { rows_v1::Rows::read(rights[0], rights[1]) };
        let mut named = 0;
        for row in 0..rights.len() {
            let Some(rows_v1::Cell::Text(name)) = rights.cell(row, 0) else {
                return Err(Stop::Failed(Report::protocol()));
            };
            let known = unsafe { &(*self.0).metadata.capabilities };
            let Some(bit) = known.iter().position(|known| *known == name) else {
                let mut report = self.report(site, Op::UNKNOWN_CAPABILITY);
                report.fill(name);
                return Err(Stop::Failed(report));
            };
            named |= 1 << bit;
        }
        self.with(|tasks| {
            tasks.receivers.clear();
            tasks.delegated = Some(Rights(named & tasks.actor.rights.0));
        });
        Ok(Success::Word(0))
    }
}

//! Static adapter for resumable native task kernels. See scheduler_v1.h for
//! the trusted private ABI. No application-specific Rust or provider is linked.
use std::{
    collections::BTreeMap,
    ffi::c_void,
    num::NonZeroUsize,
    slice,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    thread,
};

#[path = "../../src/task/fifo.rs"]
#[allow(dead_code)]
mod fifo;
use fifo::{Fifo, Receive, Send};

#[allow(dead_code)] // Also serves the interpreter's timers and task groups.
mod scope {
    use super::{ExecutionFailure, FailureClass};
    use std::{
        collections::{BTreeMap, VecDeque},
        fmt,
    };
    type Timer = u64;
    include!("../../src/task/path.rs");
    task_path!();
    include!("../../src/task/scope.rs");
}
use scope::{Path, Scope, Ticket, Wait};

const MAX_WORKERS: usize = 64;
const MAX_CHANNELS: usize = 4096;
const MAX_CAPACITY: usize = 4096;
const MAX_BYTES: usize = 1 << 20;
static NEXT_SCOPE: AtomicU64 = AtomicU64::new(1);

const OK: u32 = 0;
const INVALID: u32 = 1;
const LIMIT: u32 = 2;
const PENDING: u32 = 3;
const CANCELLED: u32 = 4;
const FAILED: u32 = 5;
const IDLE: u32 = 6;
const BLOCKED: u32 = 7;

const BAD_KERNEL: u64 = 1;
const KERNEL_FAILURE: u64 = 2;
const DENIED_EFFECT: u64 = 3;
const PROVIDER_FAILURE: u64 = 4;
const WORKER_FAILURE: u64 = 5;

const FINISH: u64 = 0;
const YIELD: u64 = 1;
const SEND: u64 = 2;
const RECEIVE: u64 = 3;
const EFFECT: u64 = 4;

const SENT: u64 = 1;
const RECEIVED: u64 = 2;
const SEND_CLOSED: u64 = 3;
const RECEIVE_CLOSED: u64 = 4;
const EFFECT_DONE: u64 = 5;

pub type Kernel = unsafe extern "C" fn(*const u64, *mut u64, *mut u64) -> u32;
pub type Effect =
    unsafe extern "C" fn(*mut c_void, u64, u64, u64, *const u8, usize, *mut u64) -> u32;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Failure {
    pub(crate) task: u64,
    pub(crate) kind: u64,
    pub(crate) site: u64,
    pub(crate) has_lane: u64,
    pub(crate) lane: u64,
}

#[derive(Clone, Copy)]
enum FailureClass {
    ResourceLimit,
    Precondition,
}

// The production Scope owns first-failure selection and secondary ordering.
// This adapter preserves the native site/lane words rather than rendering them.
struct ExecutionFailure {
    status: u32,
    failures: Vec<Failure>,
}

impl ExecutionFailure {
    fn new(class: FailureClass, _: &str, _: &str) -> Self {
        Self {
            status: match class {
                FailureClass::ResourceLimit => LIMIT,
                FailureClass::Precondition => INVALID,
            },
            failures: vec![],
        }
    }

    fn native(failure: Failure) -> Self {
        Self {
            status: FAILED,
            failures: vec![failure],
        }
    }

    fn annotate_task(&mut self, _: &Path) {}

    fn secondary_task(&mut self, _: &Path, failure: Self) {
        self.push_cleanup(failure);
    }

    fn push_cleanup(&mut self, failure: Self) {
        self.failures.extend(failure.failures);
    }
}

type Payload = Arc<[u8]>;

#[derive(Default)]
struct Inbox {
    tag: u64,
    payload: Option<Payload>,
    word: u64,
}

enum Exchange {
    Send(u64, Payload),
    Receive(u64),
}

struct Frame {
    kernel: Kernel,
    pc: u64,
    rights: u64,
    capture: Payload,
    inbox: Inbox,
    pending: Option<Exchange>,
}

enum Exit {
    Retry,
    Action([u64; 5]),
    Fault(u64, [u64; 3]),
}

impl Frame {
    fn evaluate(&self) -> Exit {
        let inbox = self.inbox.payload.as_deref().unwrap_or_default();
        let args = [
            self.pc,
            self.capture.as_ptr() as u64,
            self.capture.len() as u64,
            self.inbox.tag,
            inbox.as_ptr() as u64,
            inbox.len() as u64,
            self.inbox.word,
        ];
        let mut output = [u64::MAX; 5];
        let mut failure = [u64::MAX; 3];
        // The trusted kernel receives no scheduler or provider pointer. Its
        // two loans are backed by this frame until the synchronous call ends.
        match unsafe { (self.kernel)(args.as_ptr(), output.as_mut_ptr(), failure.as_mut_ptr()) } {
            0 => Exit::Action(output),
            1 if failure[1] <= 1 && (failure[1] == 1 || failure[2] == 0) => {
                Exit::Fault(KERNEL_FAILURE, failure)
            }
            _ => Exit::Fault(BAD_KERNEL, [0; 3]),
        }
    }

    fn payload(&self, selector: u64) -> Option<&Payload> {
        match selector {
            0 => Some(&self.capture),
            1 => self.inbox.payload.as_ref(),
            _ => None,
        }
    }

    fn respond(&mut self, tag: u64, payload: Option<Payload>, word: u64) {
        self.inbox = Inbox { tag, payload, word };
    }
}

struct Channel {
    receiver: Option<usize>,
    fifo: Fifo<Payload>,
}

/// Owner-thread handle. No public field exposes a pointer into a task frame.
pub struct Scheduler {
    id: u64,
    root: Path,
    width: usize,
    ceiling: u64,
    scope: Option<Scope<Frame, u64>>,
    next_task: u16,
    channels: BTreeMap<u64, Channel>,
    failures: Vec<Failure>,
}

impl Scheduler {
    fn new(width: usize, ceiling: u64) -> Option<Self> {
        if !(1..=MAX_WORKERS).contains(&width) {
            return None;
        }
        let id = NEXT_SCOPE
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| {
                (id < u64::MAX >> 16).then_some(id + 1)
            })
            .ok()?;
        let root = Path::default();
        Some(Self {
            id,
            scope: Some(Scope::new(id, root.clone())),
            root,
            width,
            ceiling,
            next_task: 0,
            channels: BTreeMap::new(),
            failures: vec![],
        })
    }

    fn handle(&self, local: u16) -> u64 {
        (self.id << 16) | u64::from(local)
    }

    fn ticket(&self, handle: u64) -> Result<Ticket, u32> {
        let slot = handle as u16;
        if handle >> 16 != self.id || slot >= self.next_task {
            return Err(INVALID);
        }
        Ok(Ticket(self.id, usize::from(slot)))
    }

    fn spawn(
        &mut self,
        kernel: Kernel,
        pc: u64,
        capture: Payload,
        rights: u64,
    ) -> Result<u64, u32> {
        let scope = self.scope.as_mut().ok_or(FAILED)?;
        let path = self
            .root
            .child(u64::from(self.next_task))
            .expect("one scope level");
        let frame = Frame {
            kernel,
            pc,
            rights: rights & self.ceiling,
            capture,
            inbox: Inbox::default(),
            pending: None,
        };
        let Ticket(_, slot) = scope.spawn(path, frame).map_err(|failure| failure.status)?;
        self.next_task += 1;
        Ok(self.handle(slot as u16))
    }

    fn channel(&mut self, capacity: usize) -> Result<u64, u32> {
        if self.scope.is_none() {
            return Err(FAILED);
        }
        let capacity = NonZeroUsize::new(capacity)
            .filter(|n| n.get() <= MAX_CAPACITY)
            .ok_or(INVALID)?;
        if self.channels.len() == MAX_CHANNELS {
            return Err(LIMIT);
        }
        // The channel bit prevents accepting a channel as a task ticket.
        let id = self.handle(0x8000 | self.channels.len() as u16);
        self.channels.insert(
            id,
            Channel {
                receiver: None,
                fifo: Fifo::new(capacity),
            },
        );
        Ok(id)
    }

    fn wake(&mut self) {
        let channels = &self.channels;
        self.scope.as_mut().unwrap().wake(|wait| {
            let fifo = &channels[&wait.channel].fifo;
            if wait.send {
                fifo.send_ready()
            } else {
                fifo.receive_ready()
            }
        });
    }

    fn receiver_exit(&mut self, slot: usize) {
        for channel in self
            .channels
            .values_mut()
            .filter(|channel| channel.receiver == Some(slot))
        {
            drop(channel.fifo.close_receive());
        }
        self.wake();
    }

    fn cleanup_cancelled(&mut self) {
        let cancelled = self.scope.as_mut().unwrap().take_cancelled_jobs();
        for (slot, _, frame) in cancelled {
            self.receiver_exit(slot);
            drop(frame);
        }
    }

    fn cancel(&mut self, handle: u64) -> Result<(), u32> {
        let ticket = self.ticket(handle)?;
        self.scope
            .as_mut()
            .ok_or(FAILED)?
            .cancel(&self.root, ticket)
            .map_err(|failure| failure.status)?;
        self.cleanup_cancelled();
        Ok(())
    }

    fn join(&mut self, handle: u64) -> Result<u64, u32> {
        let ticket = self.ticket(handle)?;
        match self
            .scope
            .as_mut()
            .ok_or(FAILED)?
            .join(&self.root, ticket)
            .map_err(|failure| failure.status)?
        {
            Some(Some(value)) => Ok(value),
            Some(None) => Err(CANCELLED),
            None => Err(PENDING),
        }
    }

    fn close(&mut self, id: u64, direction: u32) -> Result<(), u32> {
        self.scope.as_ref().ok_or(FAILED)?;
        let fifo = &mut self.channels.get_mut(&id).ok_or(INVALID)?.fifo;
        match direction {
            0 => fifo.close_send(),
            1 => drop(fifo.close_receive()),
            _ => return Err(INVALID),
        }
        self.wake();
        Ok(())
    }

    fn fault(&mut self, slot: usize, kind: u64, [site, has_lane, lane]: [u64; 3]) {
        let failure = Failure {
            task: self.handle(slot as u16),
            kind,
            site,
            has_lane,
            lane,
        };
        self.scope
            .as_mut()
            .unwrap()
            .complete(slot, Err(ExecutionFailure::native(failure)));
        self.receiver_exit(slot);
        self.cleanup_cancelled();
    }

    fn exchange(&mut self, slot: usize, mut frame: Frame, exchange: Exchange) {
        let channel_id = match &exchange {
            Exchange::Send(id, _) | Exchange::Receive(id) => *id,
        };
        let Some(channel) = self.channels.get_mut(&channel_id) else {
            return self.fault(slot, BAD_KERNEL, [0; 3]);
        };
        frame.pending = match exchange {
            Exchange::Send(id, payload) => match channel.fifo.send(payload) {
                Send::Committed => {
                    frame.respond(SENT, None, 0);
                    None
                }
                Send::Closed(payload) => {
                    frame.respond(SEND_CLOSED, Some(payload), 0);
                    None
                }
                Send::Full(payload) => Some(Exchange::Send(id, payload)),
            },
            Exchange::Receive(id) => {
                if channel.receiver.is_some_and(|owner| owner != slot) {
                    return self.fault(slot, BAD_KERNEL, [0; 3]);
                }
                channel.receiver = Some(slot);
                match channel.fifo.receive() {
                    Receive::Value(payload) => {
                        frame.respond(RECEIVED, Some(payload), 0);
                        None
                    }
                    Receive::End => {
                        frame.respond(RECEIVE_CLOSED, None, 0);
                        None
                    }
                    Receive::Empty => Some(Exchange::Receive(id)),
                }
            }
        };
        let scope = self.scope.as_mut().unwrap();
        if let Some(pending) = &frame.pending {
            let send = matches!(pending, Exchange::Send(..));
            scope.park(
                slot,
                frame,
                Wait {
                    channel: channel_id,
                    send,
                },
            );
        } else {
            scope.yield_ready(slot, frame);
        }
        self.wake();
    }

    unsafe fn publish(
        &mut self,
        slot: usize,
        mut frame: Frame,
        exit: Exit,
        effect: Option<Effect>,
        context: *mut c_void,
    ) {
        if let Exit::Fault(kind, words) = exit {
            // Preserve secondary checked exits from already-started kernels,
            // but do not publish any successful requests once cancelled.
            return self.fault(slot, kind, words);
        }
        let scope = self.scope.as_mut().unwrap();
        if scope.cancelled(slot) {
            scope.complete(slot, Ok(None));
            self.receiver_exit(slot);
            return;
        }
        if let Exit::Retry = exit {
            let exchange = frame.pending.take().expect("retry has a pending exchange");
            return self.exchange(slot, frame, exchange);
        }
        let Exit::Action([action, next, object, selector, argument]) = exit else {
            unreachable!()
        };
        frame.pc = next;
        match action {
            FINISH => {
                scope.complete(slot, Ok(Some(next)));
                self.receiver_exit(slot);
            }
            YIELD => scope.yield_ready(slot, frame),
            SEND => {
                let Some(payload) = frame.payload(selector).cloned() else {
                    return self.fault(slot, BAD_KERNEL, [0; 3]);
                };
                self.exchange(slot, frame, Exchange::Send(object, payload));
            }
            RECEIVE => self.exchange(slot, frame, Exchange::Receive(object)),
            EFFECT => {
                if object >= 64 || frame.rights & (1 << object) == 0 {
                    return self.fault(slot, DENIED_EFFECT, [object, 0, 0]);
                }
                let Some(payload) = frame.payload(selector) else {
                    return self.fault(slot, BAD_KERNEL, [0; 3]);
                };
                let Some(effect) = effect else {
                    return self.fault(slot, PROVIDER_FAILURE, [0, 0, 0]);
                };
                let mut word = 0;
                // Only the owner thread dispatches, after all workers join.
                let status = unsafe {
                    effect(
                        context,
                        self.handle(slot as u16),
                        object,
                        argument,
                        payload.as_ptr(),
                        payload.len(),
                        &mut word,
                    )
                };
                if status != 0 {
                    return self.fault(slot, PROVIDER_FAILURE, [u64::from(status), 0, 0]);
                }
                frame.respond(EFFECT_DONE, None, word);
                self.scope.as_mut().unwrap().yield_ready(slot, frame);
            }
            _ => self.fault(slot, BAD_KERNEL, [0; 3]),
        }
    }

    unsafe fn step(&mut self, effect: Option<Effect>, context: *mut c_void) -> u32 {
        let Some(scope) = &mut self.scope else {
            return FAILED;
        };
        let mut batch = Vec::new();
        while batch.len() < self.width {
            let Some((slot, _, frame)) = scope.next() else {
                break;
            };
            batch.push((slot, frame));
        }
        if batch.is_empty() {
            return if scope.waiting() { BLOCKED } else { IDLE };
        }
        let evaluate = |frame: &Frame| {
            if frame.pending.is_some() {
                Exit::Retry
            } else {
                frame.evaluate()
            }
        };
        let exits = if batch.len() == 1 {
            vec![evaluate(&batch[0].1)]
        } else {
            thread::scope(|threads| {
                let workers: Vec<_> = batch
                    .iter()
                    .map(|(_, frame)| {
                        frame.pending.is_none().then(|| {
                            thread::Builder::new().spawn_scoped(threads, || frame.evaluate())
                        })
                    })
                    .collect();
                workers
                    .into_iter()
                    .map(|worker| match worker {
                        Some(Ok(worker)) => {
                            worker.join().unwrap_or(Exit::Fault(WORKER_FAILURE, [0; 3]))
                        }
                        Some(Err(_)) => Exit::Fault(WORKER_FAILURE, [0; 3]),
                        None => Exit::Retry,
                    })
                    .collect()
            })
        };
        for ((slot, frame), exit) in batch.into_iter().zip(exits) {
            unsafe { self.publish(slot, frame, exit, effect, context) };
        }
        if self.scope.as_ref().unwrap().failed() {
            // All running workers have joined, and parked frames were drained
            // by Scope's cancellation. Scope finish releases unjoined results.
            let Err(failure) = self.scope.take().unwrap().finish() else {
                unreachable!()
            };
            self.failures = failure.failures;
            self.channels.clear();
            FAILED
        } else {
            OK
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn nc_task_new_v1(width: usize, rights: u64) -> *mut Scheduler {
    Scheduler::new(width, rights)
        .map_or(std::ptr::null_mut(), |scope| Box::into_raw(Box::new(scope)))
}

/// # Safety
/// Pass NULL or a live handle exclusively owned by the caller, once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_task_free_v1(scope: *mut Scheduler) {
    if !scope.is_null() {
        drop(unsafe { Box::from_raw(scope) });
    }
}

/// # Safety
/// `scope` must be an exclusive live owner-thread handle if non-null. Non-null
/// `out` must be writable, `bytes` must be readable for `len` bytes, and
/// the kernel must satisfy `scheduler_v1.h` for the lifetime of the scope.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_task_spawn_v1(
    scope: *mut Scheduler,
    kernel: Option<Kernel>,
    pc: u64,
    bytes: *const u8,
    len: usize,
    rights: u64,
    out: *mut u64,
) -> u32 {
    let (Some(scope), Some(kernel)) = (unsafe { scope.as_mut() }, kernel) else {
        return INVALID;
    };
    if out.is_null() || (bytes.is_null() && len != 0) {
        return INVALID;
    }
    if len > MAX_BYTES {
        return LIMIT;
    }
    let bytes = if len == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(bytes, len) }
    };
    unsafe { write_result(out, scope.spawn(kernel, pc, bytes.into(), rights)) }
}

unsafe fn write_result(out: *mut u64, result: Result<u64, u32>) -> u32 {
    match result {
        Ok(value) => {
            unsafe { out.write(value) };
            OK
        }
        Err(status) => status,
    }
}

/// # Safety
/// Non-null `scope` must be an exclusive live owner-thread handle and
/// non-null `out` must be writable and disjoint from the scope.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_task_channel_v1(
    scope: *mut Scheduler,
    capacity: usize,
    out: *mut u64,
) -> u32 {
    let Some(scope) = (unsafe { scope.as_mut() }) else {
        return INVALID;
    };
    if out.is_null() {
        return INVALID;
    }
    unsafe { write_result(out, scope.channel(capacity)) }
}

/// # Safety
/// Non-null `scope` must be an exclusive live owner-thread handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_task_close_v1(
    scope: *mut Scheduler,
    channel: u64,
    direction: u32,
) -> u32 {
    let Some(scope) = (unsafe { scope.as_mut() }) else {
        return INVALID;
    };
    scope.close(channel, direction).err().unwrap_or(OK)
}

/// # Safety
/// Non-null `scope` must be an exclusive live owner-thread handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_task_cancel_v1(scope: *mut Scheduler, task: u64) -> u32 {
    let Some(scope) = (unsafe { scope.as_mut() }) else {
        return INVALID;
    };
    scope.cancel(task).err().unwrap_or(OK)
}

/// # Safety
/// Non-null `scope` must be an exclusive live owner-thread handle and
/// non-null `out` must be writable and disjoint from the scope.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_task_join_v1(scope: *mut Scheduler, task: u64, out: *mut u64) -> u32 {
    let Some(scope) = (unsafe { scope.as_mut() }) else {
        return INVALID;
    };
    if out.is_null() {
        return INVALID;
    }
    unsafe { write_result(out, scope.join(task)) }
}

/// # Safety
/// Non-null `scope` must be an exclusive live owner-thread handle. If
/// supplied, `effect` must obey the callback contract in `scheduler_v1.h`,
/// and `context` and its reachable state must remain valid through the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_task_step_v1(
    scope: *mut Scheduler,
    effect: Option<Effect>,
    context: *mut c_void,
) -> u32 {
    let Some(scope) = (unsafe { scope.as_mut() }) else {
        return INVALID;
    };
    unsafe { scope.step(effect, context) }
}

/// # Safety
/// Non-null `scope` must be a live owner-thread handle and non-null `out`
/// must be writable and disjoint from the scope.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_task_failure_v1(
    scope: *const Scheduler,
    index: usize,
    out: *mut Failure,
) -> u32 {
    let Some(scope) = (unsafe { scope.as_ref() }) else {
        return INVALID;
    };
    if out.is_null() {
        return INVALID;
    }
    let Some(failure) = scope.failures.get(index) else {
        return IDLE;
    };
    unsafe { out.write(*failure) };
    OK
}

#[cfg(test)]
#[path = "scheduler_v1_tests.rs"]
mod tests;

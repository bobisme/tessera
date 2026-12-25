//! Ctrl-C, SIGTERM and a closed terminal ask the process to stop; see
//! `stop_request.rs` for what follows. Only programs with a bracket or a serve
//! loop install this.
use super::{
    poll::poll,
    stop_request::{Interrupt, Stop, StopReason},
};
pub(crate) use super::stop_request::{hold, serve};
use std::{
    io,
    sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU8, Ordering::SeqCst},
    time::{Duration, Instant},
};

const SIGNALS: [libc::c_int; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];
const FINISHING: &[u8] = b"\nfinishing current work; press Ctrl-C again to cancel it\n";
const CLEANING: &[u8] = b"\ncleaning up; press Ctrl-C again to quit now\n";
/// `timeout` and some script runners send one request twice, to the process
/// and to its group. A repeat this soon after the last signal is ignored.
const REPEAT_MILLIS: i64 = 100;

/// One step towards the end of the program.
struct Stage {
    /// The signal that began it, or zero.
    signal: AtomicI32,
    /// Readable from this stage or a later one on, so that a signal just
    /// before a wait ends it too.
    wake: [AtomicI32; 2],
}

impl Stage {
    const fn new() -> Self {
        Self {
            signal: AtomicI32::new(0),
            wake: [AtomicI32::new(-1), AtomicI32::new(-1)],
        }
    }
}

static REQUESTED: Stage = Stage::new();
static CANCELLED: Stage = Stage::new();
/// When the last signal came, or zero while a handler is beginning a stage.
static ARRIVED: AtomicI64 = AtomicI64::new(0);
/// The `Interrupt` of the current wait.
static INTERRUPT: AtomicU8 = AtomicU8::new(Interrupt::Never as u8);
static TERMINAL: AtomicBool = AtomicBool::new(false);

/// This can run between any two instructions, so it only uses atomics and
/// calls that POSIX allows in a signal handler.
extern "C" fn handle(signal: libc::c_int) {
    // SAFETY: errno belongs to this thread, and its address is valid.
    unsafe {
        let errno = *libc::__errno_location();
        advance(signal);
        *libc::__errno_location() = errno;
    }
}

fn advance(signal: libc::c_int) {
    let now = millis();
    let stop = current();
    if stop != Stop::Running {
        // Zero means that this interrupts the handler of the last signal.
        let last = ARRIVED.load(SeqCst);
        if last == 0 {
            return;
        }
        ARRIVED.store(now, SeqCst);
        if now - last < REPEAT_MILLIS {
            return;
        }
    }
    let (stage, message) = match stop.after_process_signal(reason(signal)) {
        Some(Stop::Requested(_)) => (&REQUESTED, FINISHING),
        Some(_) => (&CANCELLED, CLEANING),
        None => return end_by(signal),
    };
    ARRIVED.store(0, SeqCst);
    let first = stage
        .signal
        .compare_exchange(0, signal, SeqCst, SeqCst)
        .is_ok();
    ARRIVED.store(now, SeqCst);
    if !first {
        return;
    }
    // SAFETY: the buffers are valid for their lengths.
    unsafe {
        if current().ends_wait(Interrupt::Cancelled) {
            libc::write(CANCELLED.wake[1].load(SeqCst), b"!".as_ptr().cast(), 1);
        }
        libc::write(REQUESTED.wake[1].load(SeqCst), b"!".as_ptr().cast(), 1);
        if signal == libc::SIGINT && TERMINAL.load(SeqCst) {
            libc::write(2, message.as_ptr().cast(), message.len());
        }
    }
}

fn reason(signal: libc::c_int) -> StopReason {
    match signal {
        libc::SIGINT => StopReason::Interrupted,
        libc::SIGHUP => StopReason::Disconnected,
        _ => StopReason::Terminated,
    }
}

fn current() -> Stop {
    match [&REQUESTED, &CANCELLED].map(|stage| stage.signal.load(SeqCst)) {
        [0, 0] => Stop::Running,
        [signal, 0] => Stop::Requested(reason(signal)),
        [_, signal] => Stop::Cancelled(reason(signal)),
    }
}

fn millis() -> i64 {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `now` is valid for writes.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };
    now.tv_sec * 1000 + now.tv_nsec / 1_000_000
}

/// Take the default action, which ends the process. Inside the handler, it
/// happens when the handler returns.
fn end_by(signal: libc::c_int) {
    // SAFETY: these are signals that a process may handle.
    unsafe {
        // The first process of a container has no default actions.
        if libc::getpid() == 1 {
            libc::_exit(128 + signal);
        }
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
}

/// Handle the signals from now on, except those that the parent process told
/// this one to ignore, as `nohup` does.
pub(crate) fn install() -> io::Result<()> {
    // SAFETY: `ends` has room for both descriptors, and `handle` is an
    // `extern "C"` function that takes the signal number.
    unsafe {
        for stage in [&REQUESTED, &CANCELLED] {
            let mut ends = [-1; 2];
            if libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) != 0 {
                return Err(io::Error::last_os_error());
            }
            stage.wake[0].store(ends[0], SeqCst);
            stage.wake[1].store(ends[1], SeqCst);
        }
        TERMINAL.store(libc::isatty(2) == 1, SeqCst);
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = handle as extern "C" fn(libc::c_int) as *const () as usize;
        // A task of a packaged program has a small stack, so the handler runs
        // on the one that the thread has for this, if any.
        action.sa_flags = libc::SA_RESTART | libc::SA_ONSTACK;
        for signal in SIGNALS {
            let mut before: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(signal, std::ptr::null(), &mut before) != 0
                || before.sa_sigaction != libc::SIG_IGN
                    && libc::sigaction(signal, &action, std::ptr::null_mut()) != 0
            {
                return Err(io::Error::last_os_error());
            }
        }
    }
    Ok(())
}

/// End the process as the signal that cancelled the program would have.
pub(crate) fn finish() -> ! {
    let signal = CANCELLED.signal.load(SeqCst);
    end_by(signal);
    std::process::exit(128 + signal)
}

/// Say which stop ends the waits that follow early. Return how far a request
/// to stop the program has gone.
pub(crate) fn interrupt_waits(by: Interrupt) -> Stop {
    INTERRUPT.store(by as u8, SeqCst);
    current()
}

fn interrupt() -> Interrupt {
    [Interrupt::Never, Interrupt::Cancelled, Interrupt::Requested]
        [usize::from(INTERRUPT.load(SeqCst))]
}

/// Whether the current wait must end now.
pub(crate) fn interrupted() -> bool {
    current().ends_wait(interrupt())
}

/// What a receiving call returns when it ends early. The program does not see
/// it, because it is cancelled. `Interrupted` would mean trying again.
pub(crate) fn interrupted_error() -> io::Error {
    io::ErrorKind::ConnectionAborted.into()
}

/// Sleep for `limit`, or until a signal ends this wait.
pub(crate) fn sleep(limit: Duration) {
    if interrupt() == Interrupt::Never {
        return std::thread::sleep(limit);
    }
    let end = Instant::now().checked_add(limit);
    while !interrupted() {
        let left = end.map(|end| end.saturating_duration_since(Instant::now()));
        if left.is_some_and(|left| left.is_zero()) {
            return;
        }
        wait(-1, left);
    }
}

/// A descriptor that is readable once a signal ends the current wait, or a
/// negative number if none does. It stays readable, so a signal just before
/// the wait ends it too.
pub(crate) fn wake_descriptor() -> libc::c_int {
    let stage = match interrupt() {
        Interrupt::Never => return -1,
        Interrupt::Cancelled => &CANCELLED,
        Interrupt::Requested => &REQUESTED,
    };
    stage.wake[0].load(SeqCst)
}

/// Wait until `fd` is readable, a signal has arrived or `limit` has passed.
fn wait(fd: libc::c_int, limit: Option<Duration>) {
    let mut watched = [fd, wake_descriptor()].map(|fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    });
    poll(&mut watched, limit);
}

/// Standard input whose reads a signal can end. It has no buffer, because a
/// buffer could hold data while the descriptor has none.
pub(crate) struct Stdin;

impl io::Read for Stdin {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if interrupt() != Interrupt::Never {
            wait(0, None);
            if interrupted() {
                return Err(interrupted_error());
            }
        }
        // SAFETY: `output` is valid for writes of its length.
        let count = unsafe { libc::read(0, output.as_mut_ptr().cast(), output.len()) };
        usize::try_from(count).map_err(|_| io::Error::last_os_error())
    }
}

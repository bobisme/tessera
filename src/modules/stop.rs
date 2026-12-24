//! Requests to stop the process: Ctrl-C, SIGTERM and a closed terminal. Only
//! programs with a bracket install this. While a bracket is open, the first
//! signal asks the program to stop, so that it releases what it holds. The
//! next one ends the process at once, as does any signal while none is open.
use std::{
    io,
    sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicUsize, Ordering::SeqCst},
    time::{Duration, Instant},
};

const SIGNALS: [libc::c_int; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];
const MESSAGE: &[u8] = b"\ncleaning up; press Ctrl-C again to quit now\n";
/// `timeout` and some script runners send one request twice, to the process
/// and to its group. A repeat this soon after the first signal is ignored.
const REPEAT_MILLIS: i64 = 100;

/// The signal that asked the program to stop, or zero, and when it arrived.
static SIGNAL: AtomicI32 = AtomicI32::new(0);
static ARRIVED: AtomicI64 = AtomicI64::new(0);
/// Readable from that signal on, so that one just before a wait ends it too.
static WAKE: [AtomicI32; 2] = [AtomicI32::new(-1), AtomicI32::new(-1)];
/// How many brackets are open.
static HELD: AtomicUsize = AtomicUsize::new(0);
/// Whether the current wait ends early for a signal.
static INTERRUPT: AtomicBool = AtomicBool::new(false);
static TERMINAL: AtomicBool = AtomicBool::new(false);

/// This can run between any two instructions, so it only uses atomics and
/// calls that POSIX allows in a signal handler.
extern "C" fn handle(signal: libc::c_int) {
    // SAFETY: all pointers are valid, and errno belongs to this thread.
    unsafe {
        let errno = *libc::__errno_location();
        let now = millis();
        if HELD.load(SeqCst) == 0 {
            end_by(signal);
        } else if SIGNAL.compare_exchange(0, signal, SeqCst, SeqCst).is_ok() {
            ARRIVED.store(now, SeqCst);
            libc::write(WAKE[1].load(SeqCst), b"!".as_ptr().cast(), 1);
            if signal == libc::SIGINT && TERMINAL.load(SeqCst) {
                libc::write(2, MESSAGE.as_ptr().cast(), MESSAGE.len());
            }
        } else {
            // Zero means that this interrupts the handler of the first signal.
            let first = ARRIVED.load(SeqCst);
            if first != 0 && now - first >= REPEAT_MILLIS {
                end_by(signal);
            }
        }
        *libc::__errno_location() = errno;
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
    let mut ends = [-1; 2];
    // SAFETY: `ends` has room for both descriptors, and `handle` is an
    // `extern "C"` function that takes the signal number.
    unsafe {
        if libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) != 0 {
            return Err(io::Error::last_os_error());
        }
        WAKE[0].store(ends[0], SeqCst);
        WAKE[1].store(ends[1], SeqCst);
        TERMINAL.store(libc::isatty(2) == 1, SeqCst);
        let handler = handle as extern "C" fn(libc::c_int) as *const () as usize;
        for signal in SIGNALS {
            if libc::signal(signal, handler) == libc::SIG_IGN {
                libc::signal(signal, libc::SIG_IGN);
            }
        }
    }
    Ok(())
}

/// Something that the program must release. Until this is dropped, a signal
/// asks the program to stop instead of ending it.
pub(crate) struct Held(());

pub(crate) fn hold() -> Held {
    HELD.fetch_add(1, SeqCst);
    Held(())
}

impl Drop for Held {
    fn drop(&mut self) {
        HELD.fetch_sub(1, SeqCst);
    }
}

/// End the process as the first signal would have.
pub(crate) fn finish() -> ! {
    let signal = SIGNAL.load(SeqCst);
    end_by(signal);
    std::process::exit(128 + signal)
}

/// Let a signal end the waits that follow early, or not. Return whether one
/// has asked the program to stop.
pub(crate) fn interrupt_waits(allow: bool) -> bool {
    INTERRUPT.store(allow, SeqCst);
    SIGNAL.load(SeqCst) != 0
}

/// Whether the current wait must end now.
pub(crate) fn interrupted() -> bool {
    INTERRUPT.load(SeqCst) && SIGNAL.load(SeqCst) != 0
}

/// What a receiving call returns when it ends early. The program does not see
/// it, because it is cancelled. `Interrupted` would mean trying again.
pub(crate) fn interrupted_error() -> io::Error {
    io::ErrorKind::ConnectionAborted.into()
}

/// Sleep for `limit`, or until a signal ends this wait.
pub(crate) fn sleep(limit: Duration) {
    if !INTERRUPT.load(SeqCst) {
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

/// Wait until a read of `fd` can go on, a signal ends this wait or `limit` has
/// passed. A signal just before a blocking read would not end the read.
pub(crate) fn wait_to_read(fd: libc::c_int, limit: Duration) {
    if INTERRUPT.load(SeqCst) {
        wait(fd, Some(limit));
    }
}

/// Wait until `fd` is readable, a signal has arrived or `limit` has passed.
fn wait(fd: libc::c_int, limit: Option<Duration>) {
    let mut watched = [fd, WAKE[0].load(SeqCst)].map(|fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    });
    let limit = limit.map(|limit| libc::timespec {
        tv_sec: limit.as_secs().try_into().unwrap_or(i64::MAX),
        tv_nsec: limit.subsec_nanos().into(),
    });
    let limit = limit.as_ref().map_or(std::ptr::null(), std::ptr::from_ref);
    // SAFETY: the array has two entries, and `limit` is null or valid. Any
    // error is an interruption, or shows up in the call that follows.
    unsafe { libc::ppoll(watched.as_mut_ptr(), 2, limit, std::ptr::null()) };
}

/// Standard input whose reads a signal can end. It has no buffer, because a
/// buffer could hold data while the descriptor has none.
pub(crate) struct Stdin;

impl io::Read for Stdin {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if INTERRUPT.load(SeqCst) {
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

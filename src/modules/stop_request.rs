//! Requests to stop the program, as the runtime and its host see them. The
//! first signal asks running serve loops to finish. If there are none, or with
//! the next signal, the program is cancelled, so that it releases what its open
//! brackets hold. When there is nothing left to wait for, a signal ends the
//! process at once.
use std::{
    cell::Cell,
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
};

/// Why a program was asked to stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    /// Ctrl-C.
    Interrupted,
    /// SIGTERM.
    Terminated,
    /// SIGHUP, such as when a terminal closes.
    Disconnected,
    /// The program itself or its host asked.
    Requested,
}

/// How far a request to stop the program has gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    Running,
    /// Serve loops take no more work, and the rest of the program finishes.
    Requested(StopReason),
    /// Everything is cancelled, and open brackets release what they hold.
    Cancelled(StopReason),
}

/// Which stop ends the waits that follow early.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interrupt {
    Never,
    Cancelled,
    Requested,
}

#[allow(dead_code)] // Native programs use a part of this.
impl Stop {
    /// Where the next signal takes the program that this thread runs. `None`
    /// means that the process ends at once.
    pub fn after_signal(self, reason: StopReason) -> Option<Self> {
        let [serving, held] = HERE.with(|counts| counts.each_ref().map(|count| count.get() != 0));
        self.next(reason, serving, held)
    }

    /// The same for the only program of this process, in a signal handler.
    pub(crate) fn after_process_signal(self, reason: StopReason) -> Option<Self> {
        let [serving, held] = COUNTS.each_ref().map(|count| count.load(SeqCst) != 0);
        self.next(reason, serving, held)
    }

    fn next(self, reason: StopReason, serving: bool, held: bool) -> Option<Self> {
        match self {
            Self::Running if serving => Some(Self::Requested(reason)),
            Self::Running | Self::Requested(_) if held => Some(Self::Cancelled(reason)),
            _ => None,
        }
    }

    pub fn ends_wait(self, by: Interrupt) -> bool {
        match by {
            Interrupt::Never => false,
            Interrupt::Cancelled => matches!(self, Self::Cancelled(_)),
            Interrupt::Requested => self != Self::Running,
        }
    }
}

/// How many serve loops run, and how many brackets are open.
static COUNTS: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
thread_local! {
    /// The same for this thread, because simulations run side by side.
    static HERE: [Cell<usize>; 2] = const { [Cell::new(0), Cell::new(0)] };
}

/// Something that a stop has to wait for. Until this is dropped, a signal does
/// not end the process at once.
pub(crate) struct Held(usize);

/// A running serve loop.
pub(crate) fn serve() -> Held {
    Held::new(0)
}

/// An open bracket.
pub(crate) fn hold() -> Held {
    Held::new(1)
}

impl Held {
    fn new(kind: usize) -> Self {
        COUNTS[kind].fetch_add(1, SeqCst);
        HERE.with(|counts| counts[kind].update(|count| count + 1));
        Self(kind)
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        COUNTS[self.0].fetch_sub(1, SeqCst);
        HERE.with(|counts| counts[self.0].update(|count| count - 1));
    }
}

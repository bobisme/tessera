//! Signals, as the rest of the provider launcher sees them. Only a program that
//! has something to finish or to release handles them (`Form::FlatStop`). That
//! form fills in the table here. Nothing else refers to the code behind it, so
//! linkers leave it out of every other program, where a signal ends the process
//! at once and no wait ends early.
use super::{
    provider, signals,
    stop_request::{Interrupt, Stop},
};
use std::{
    hint::black_box,
    io, ptr,
    sync::atomic::{AtomicPtr, Ordering::Relaxed},
    time::Duration,
};

struct Table {
    interrupt_waits: fn(Interrupt) -> Stop,
    finish: fn() -> !,
    interrupted: fn() -> bool,
    sleep: fn(Duration),
    #[cfg_attr(not(feature = "ordered-network"), allow(dead_code))]
    wake_descriptor: fn() -> i32,
}

static HANDLED: AtomicPtr<Table> = AtomicPtr::new(ptr::null_mut());

fn table() -> Option<&'static Table> {
    // SAFETY: this is null, or `install` has stored the address of a static.
    unsafe { HANDLED.load(Relaxed).as_ref() }
}

/// Handle signals from now on. Only `Form::FlatStop` may refer to this.
pub(super) fn install() -> io::Result<()> {
    provider::handler_stack();
    provider::brackets::install();
    static TABLE: Table = Table {
        interrupt_waits: signals::interrupt_waits,
        finish: signals::finish,
        interrupted: signals::interrupted,
        sleep: signals::sleep,
        wake_descriptor: signals::wake_descriptor,
    };
    signals::interrupt_waits(Interrupt::Never);
    signals::install()?;
    // An optimizer that knows the only table calls its functions directly, and
    // then every program needs them.
    HANDLED.store(black_box(&raw const TABLE).cast_mut(), Relaxed);
    Ok(())
}

/// Whether this program handles signals.
pub(super) fn handled() -> bool {
    table().is_some()
}

/// Say which stop ends the waits that follow early. Return how far a request to
/// stop the program has gone.
pub(super) fn interrupt_waits(by: Interrupt) -> Stop {
    table().map_or(Stop::Running, |table| (table.interrupt_waits)(by))
}

/// End the process as the signal that cancelled the program would have. Without
/// one this returns.
pub(super) fn finish() {
    if let Some(table) = table()
        && let Stop::Cancelled(_) = interrupt_waits(Interrupt::Never)
    {
        (table.finish)();
    }
}

/// Whether the current wait must end now.
pub(super) fn interrupted() -> bool {
    table().is_some_and(|table| (table.interrupted)())
}

/// Sleep for `limit`, or until a signal ends this wait.
pub(super) fn sleep(limit: Duration) {
    match table() {
        Some(table) => (table.sleep)(limit),
        None => std::thread::sleep(limit),
    }
}

/// See `src/modules/stop.rs`.
#[cfg(feature = "ordered-network")]
pub(super) fn interrupted_error() -> io::Error {
    io::ErrorKind::ConnectionAborted.into()
}

/// A descriptor that is readable once a signal ends the current wait, or a
/// negative number.
#[cfg(feature = "ordered-network")]
pub(super) fn wake_descriptor() -> i32 {
    table().map_or(-1, |table| (table.wake_descriptor)())
}

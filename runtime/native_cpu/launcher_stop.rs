//! Signals, as the rest of the provider launcher sees them. Only a program that
//! has something to finish or to release handles them (`Form::FlatStop`). That
//! form fills in the table here. Nothing else refers to the code behind it, so
//! linkers leave it out of every other program, where a signal ends the process
//! at once and no wait ends early.
use super::{provider, signals, stop_request};
use std::{
    hint::black_box,
    io, ptr,
    sync::atomic::{AtomicPtr, Ordering::Relaxed},
    time::Duration,
};

struct Table {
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
    static TABLE: Table = Table {
        interrupted: signals::interrupted,
        sleep: signals::sleep,
        wake_descriptor: signals::wake_descriptor,
    };
    signals::interrupt_waits(stop_request::Interrupt::Never);
    signals::install()?;
    // An optimizer that knows the only table calls its functions directly, and
    // then every program needs them.
    HANDLED.store(black_box(&raw const TABLE).cast_mut(), Relaxed);
    Ok(())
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

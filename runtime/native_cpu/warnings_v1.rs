//! The warnings of one invocation. As in the interpreter, they appear only if
//! the entry succeeds: first those of the compiler, then precision warnings in
//! the order they happened.
use super::utf8::text;
use std::{
    io::{self, Write},
    mem,
    sync::{Mutex, PoisonError},
};

static HELD: Mutex<Vec<(String, i64)>> = Mutex::new(Vec::new());

/// Hold a warning about an Int converted to F64 at a source line. The
/// place ends with the separator before the message.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_warn_inexact_v1(args: *const u64, _: *mut u64, _: *mut u64) -> u32 {
    let [place, bytes, value] = unsafe { args.cast::<[u64; 3]>().read() };
    let place = unsafe { text(place, bytes) }.unwrap_or_default().to_owned();
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    held.push((place, value as i64));
    0
}

/// `known` has the compiler's warnings, one on each line.
pub(super) fn publish(known: &str) {
    let held = mem::take(&mut *HELD.lock().unwrap_or_else(PoisonError::into_inner));
    if known.is_empty() && held.is_empty() {
        return;
    }
    let mut stderr = io::stderr().lock();
    // Losing a warning must not lose the result.
    if !known.is_empty() {
        let _ = writeln!(stderr, "{known}");
    }
    for (place, value) in held {
        let _ = writeln!(
            stderr,
            "{place}warning: Int {value} may lose precision when converted implicitly to F64 (magnitude above 2^53)"
        );
    }
}

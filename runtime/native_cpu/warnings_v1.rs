//! Precision warnings of one invocation. As in the interpreter, they appear
//! only if the entry succeeds, in the order they happened.
use super::utf8::text;
use std::{
    io::{self, Write},
    mem,
    sync::{Mutex, PoisonError},
};

static HELD: Mutex<Vec<(String, i64)>> = Mutex::new(Vec::new());

/// Hold a warning about an Int converted to Real at a source line. The
/// place ends with the separator before the message.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_warn_inexact_v1(args: *const u64, _: *mut u64, _: *mut u64) -> u32 {
    let [place, bytes, value] = unsafe { args.cast::<[u64; 3]>().read() };
    let place = unsafe { text(place, bytes) }.unwrap_or_default().to_owned();
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    held.push((place, value as i64));
    0
}

pub(super) fn publish() {
    let held = mem::take(&mut *HELD.lock().unwrap_or_else(PoisonError::into_inner));
    if held.is_empty() {
        return;
    }
    let mut stderr = io::stderr().lock();
    for (place, value) in held {
        // Losing a warning must not lose the result.
        let _ = writeln!(
            stderr,
            "{place}warning: Int {value} may lose precision when converted implicitly to Real (magnitude above 2^53)"
        );
    }
}

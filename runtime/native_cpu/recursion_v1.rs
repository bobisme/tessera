//! The stack of functions that call themselves (bn-592ew).
//!
//! Such a function has no effects, so it never waits, and all tasks run on one
//! thread. One stack therefore serves the whole process: a call from outside
//! moves to it and is back before anything else runs. Calls inside are ordinary
//! calls. How deep they go does not depend on the stack of the process or on
//! the 1 MiB of a task.
use corosensei::stack::{Stack, StackPointer};
use std::{
    ffi::{c_int, c_void},
    ptr,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
};

/// Address space. Only touched pages use memory, and they stay for later calls.
const SPACE: usize = 256 << 20;
const GUARD: usize = 1 << 20;
/// What a call has left once [`nc_recursion_room_v1`] has let it start. It is
/// what Linux usually gives the entry of a program, for the same helpers.
const RESERVE: usize = 8 << 20;

/// The lowest address of the mapping, or zero before the first call.
static LOW: AtomicUsize = AtomicUsize::new(0);
/// Whether the program is on this stack.
static INSIDE: AtomicBool = AtomicBool::new(false);

// The launcher without a provider has no `libc` crate, but links the library.
unsafe extern "C" {
    fn mmap(
        at: *mut c_void,
        size: usize,
        access: c_int,
        flags: c_int,
        file: c_int,
        from: i64,
    ) -> *mut c_void;
    fn munmap(at: *mut c_void, size: usize) -> c_int;
    fn mprotect(at: *mut c_void, size: usize, access: c_int) -> c_int;
}
const NO_ACCESS: c_int = 0;
const READ_WRITE: c_int = 1 | 2;
/// Private, anonymous, without a reservation of memory, and a stack, which gets
/// no huge pages.
const FLAGS: c_int = 0x02 | 0x20 | 0x4000 | 0x20000;

struct Deep(StackPointer);

// SAFETY: the mapping lasts as long as the process, its lowest pages allow no
// access, and `INSIDE` keeps two calls from starting at its top.
unsafe impl Stack for Deep {
    fn base(&self) -> StackPointer {
        self.0.checked_add(SPACE).expect("a mapping")
    }

    fn limit(&self) -> StackPointer {
        self.0
    }
}

fn map() -> bool {
    if LOW.load(Relaxed) != 0 {
        return true;
    }
    let start = unsafe { mmap(ptr::null_mut(), SPACE, READ_WRITE, FLAGS, -1, 0) };
    if start.addr() == usize::MAX {
        return false;
    }
    if unsafe { mprotect(start, GUARD, NO_ACCESS) } != 0 {
        unsafe { munmap(start, SPACE) };
        return false;
    }
    LOW.store(start.addr(), Relaxed);
    true
}

/// Make the stack, before a call from outside. Returns whether the system
/// refused it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_recursion_ready_v1(_: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    unsafe { out.write((!map()).into()) };
    0
}

/// Returns whether too little is left for one more call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_recursion_room_v1(_: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let here = 0u8;
    let least = LOW.load(Relaxed) + GUARD + RESERVE;
    unsafe { out.write(((&raw const here).addr() < least).into()) };
    0
}

/// The last word is the entry of a general copy. A fast one does not read it.
type Compiled = unsafe extern "C" fn(*const u64, *mut u64, *mut u64, u64) -> u32;

/// Call a recursive function from outside. If the program is on the stack
/// already, because a recursive function called a helper that calls this one,
/// the call stays where it is.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_recursion_enter_v1(
    callee: Compiled,
    args: *const u64,
    results: *mut u64,
    failure: *mut u64,
) -> u32 {
    inside(|| unsafe { callee(args, results, failure, 0) })
}

/// Run something on this stack, once it exists.
#[inline]
fn inside<R>(call: impl FnOnce() -> R) -> R {
    if INSIDE.load(Relaxed) {
        return call();
    }
    let Some(low) = StackPointer::new(LOW.load(Relaxed)) else {
        // Generated code asks `nc_recursion_ready_v1` before.
        std::process::abort();
    };
    INSIDE.store(true, Relaxed);
    // Neither the check of a task's stack nor the report about its guard may
    // mistake this stack for it.
    #[cfg(feature = "ordered-provider")]
    let result = super::provider::off_task(|| corosensei::on_stack(Deep(low), call));
    #[cfg(not(feature = "ordered-provider"))]
    let result = corosensei::on_stack(Deep(low), call);
    INSIDE.store(false, Relaxed);
    result
}

/// Run a helper with at least [`RESERVE`] bytes of stack, wherever it is called.
/// It must not wait for anything or call the program. `None` if the system
/// refused the stack.
#[allow(dead_code)] // Most launchers have no such helper.
pub(super) fn with_room<R>(helper: impl FnOnce() -> R) -> Option<R> {
    map().then(|| inside(helper))
}

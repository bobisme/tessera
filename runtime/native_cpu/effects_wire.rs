//! Shared private call frame for the emitter-side shims and provider binding.
use core::ffi::c_void;

pub(crate) const TEXT: u64 = 0;
pub(crate) const TWO_TEXTS: u64 = 1;
pub(crate) const CONTROL: u64 = 2;
pub(crate) const TEXT_WORD: u64 = 3;
pub(crate) const STEP: u64 = 2;

#[repr(C)]
pub(crate) struct Context {
    pub(crate) state: *mut c_void,
    pub(crate) dispatch: unsafe extern "C" fn(*mut c_void, u64, *const u64, *mut u64),
}

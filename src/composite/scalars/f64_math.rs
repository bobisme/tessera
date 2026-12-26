//! The functions of an F64 behind `std.math`. They depend only on the `pxfm`
//! crate and not on the C library, whose results differ between versions and
//! processors. Native programs can compile the same file (bn-ckec8). Tested on
//! x86-64. On ARM, `pxfm` compiles other code, and nobody has compared it.
//!
//! `pxfm` has two versions of each function and asks the processor once which
//! one to run: with or without fused multiplication (FMA). Both give the same
//! bits (`tests/std_f64.rs`).
pub(super) use pxfm::{
    f_acos as acos, f_asin as asin, f_atan as atan, f_atan2 as atan2, f_cos as cos, f_exp as exp,
    f_log as ln, f_log2 as log2, f_log10 as log10, f_pow as power, f_sin as sin, f_tan as tan,
    f_tanh as tanh,
};

/// Exact for every pair of numbers, with the sign of `a`.
pub(super) fn remainder(a: f64, b: f64) -> f64 {
    a % b
}

/// An F64 is always finite, so another result is a failure. `call` is what was
/// computed, such as `ln(0)`.
pub(super) fn checked(value: f64, call: impl FnOnce() -> String) -> Result<f64, String> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(format!("{} is not a finite number", call()))
    }
}

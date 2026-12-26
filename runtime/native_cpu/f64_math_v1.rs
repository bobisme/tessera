//! The F64 functions of `std.math`, from the source that the interpreter uses
//! (`bn-ckec8`). Each is a function of its own, so that a program has only
//! those that it calls.
#[path = "../../src/composite/scalars/f64_math.rs"]
mod f64_math;

/// Write `(value, address, bytes)`. The last two words are zero, or the text of
/// a failure (`Detail::Text`), which nothing releases.
unsafe fn publish(value: f64, call: impl FnOnce() -> String, out: *mut u64) -> u32 {
    let words = match f64_math::checked(value, call) {
        Ok(value) => [value.to_bits(), 0, 0],
        Err(message) => {
            let message = message.leak();
            [0, message.as_ptr() as u64, message.len() as u64]
        }
    };
    unsafe { out.cast::<[u64; 3]>().write(words) };
    0
}

#[cold]
#[inline(never)]
fn call_of_one(name: &str, x: f64) -> String {
    format!("{name}({x})")
}

#[cold]
#[inline(never)]
fn call_of_two(name: &str, a: f64, b: f64) -> String {
    format!("{name}({a}, {b})")
}

macro_rules! one {
    ($($symbol:ident $function:ident;)*) => { $(
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $symbol(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
            let x = unsafe { args.cast::<f64>().read() };
            let call = || call_of_one(stringify!($function), x);
            unsafe { publish(f64_math::$function(x), call, out) }
        }
    )* };
}

macro_rules! two {
    ($($symbol:ident $function:ident;)*) => { $(
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $symbol(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
            let [a, b] = unsafe { args.cast::<[f64; 2]>().read() };
            let call = || call_of_two(stringify!($function), a, b);
            unsafe { publish(f64_math::$function(a, b), call, out) }
        }
    )* };
}

one! {
    nc_f64_acos_v1 acos;
    nc_f64_asin_v1 asin;
    nc_f64_atan_v1 atan;
    nc_f64_cos_v1 cos;
    nc_f64_exp_v1 exp;
    nc_f64_ln_v1 ln;
    nc_f64_log10_v1 log10;
    nc_f64_log2_v1 log2;
    nc_f64_sin_v1 sin;
    nc_f64_tan_v1 tan;
    nc_f64_tanh_v1 tanh;
}

two! {
    nc_f64_atan2_v1 atan2;
    nc_f64_power_v1 power;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_f64_remainder_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [a, b] = unsafe { args.cast::<[f64; 2]>().read() };
    let call = || format!("the remainder of {a} and {b}");
    unsafe { publish(f64_math::remainder(a, b), call, out) }
}

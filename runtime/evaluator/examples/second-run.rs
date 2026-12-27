//! `second-run PLAN` reads the input of a program and runs its plan with the evaluator
//! alone, for `tests/evaluator.rs`. As a native program does, it contains the functions
//! of the runtime that its plan asks for, and says so if it has to do without one:
//! `second-run PLAN SYMBOL` is a program that lacks this symbol.
use std::{io::Read, process::ExitCode, sync::OnceLock};
use tessera_evaluator::second_run::{Function, Input, Plan, run};

#[allow(dead_code)] // The runtime has more than these functions.
#[path = "../../native_cpu"]
mod runtime {
    pub mod f64_math_v1;
    pub mod graphemes_v1;
    pub mod rows_v1;
    pub mod sequence_i64_v1;
    pub mod unicode_v1;
    pub mod utf8_v1;
    pub use utf8_v1 as utf8;
}
use runtime::{f64_math_v1::*, graphemes_v1::*, sequence_i64_v1::*, unicode_v1::*, utf8_v1::*};

/// The symbols that the plan asks for, as the build would link them.
static LINKED: OnceLock<Vec<&'static str>> = OnceLock::new();

macro_rules! provider {
    ($($symbol:ident)*) => {
        fn provider(symbol: &str) -> Option<Function> {
            // The evaluator may only call what the plan names.
            if !LINKED.get().unwrap().contains(&symbol) {
                return None;
            }
            match symbol {
                $(stringify!($symbol) => Some($symbol),)*
                _ => None,
            }
        }
    };
}
provider! {
    nc_f64_acos_v1 nc_f64_asin_v1 nc_f64_atan_v1 nc_f64_atan2_v1 nc_f64_cos_v1
    nc_f64_exp_v1 nc_f64_ln_v1 nc_f64_log10_v1 nc_f64_log2_v1 nc_f64_power_v1
    nc_f64_remainder_v1 nc_f64_sin_v1 nc_f64_tan_v1 nc_f64_tanh_v1 nc_unicode_lower_v1
    nc_unicode_upper_v1 nc_unicode_is_letter_v1 nc_unicode_is_upper_v1
    nc_unicode_is_lower_v1 nc_unicode_normalize_v1 nc_unicode_grapheme_offsets_v1
    nc_utf8_release_v1 nc_seq_i64_release_v1
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("a plan");
    let without = args.next();
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text).unwrap();
    let Ok(plan) = Plan::read(&std::fs::read(path).unwrap()) else {
        eprintln!("not a plan of this source");
        return ExitCode::from(2);
    };
    let linked = plan
        .symbols()
        .filter(|symbol| without.as_deref() != Some(symbol));
    LINKED.set(linked.collect()).unwrap();
    let input = Input {
        text: &text,
        dims: "",
    };
    match run(&plan, input, provider, None) {
        Ok((output, _)) => {
            println!("{}", output.trim_end());
            ExitCode::SUCCESS
        }
        Err(failure) => {
            eprintln!("{}", failure.message);
            ExitCode::FAILURE
        }
    }
}

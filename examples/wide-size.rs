//! What an evaluator costs in bytes. WIDE=none|scalars|all|source at compile time.
use std::hint::black_box;
use tessera::{composite::Program, wide_trial};
fn main() {
    let raw = std::env::args().nth(1).unwrap_or_default();
    let result = match option_env!("WIDE") {
        Some("scalars") | Some("all") => {
            // A decoder would give this. No constructor of a program is linked.
            let at: *const Program = black_box(std::ptr::null());
            if at.is_null() { return }
            let program = unsafe { &*at };
            if option_env!("WIDE") == Some("all") { wide_trial::evaluate_all(program, &raw) } else { wide_trial::evaluate_scalars(program, &raw) }
        }
        Some("source") => {
            let source = std::env::args().nth(2).unwrap_or_default();
            tessera::modules::Project::from_stdin(source).and_then(|p| p.link()).and_then(|l| l.trial_program())
                .and_then(|p| wide_trial::evaluate_all(&p, &raw))
        }
        _ => Ok(raw),
    };
    match result { Ok(t) => println!("{t}"), Err(e) => { eprintln!("{e}"); std::process::exit(1) } }
}

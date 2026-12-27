//! Run a program again from the start, with Ints of any size, after its native code
//! stopped at 64 bits (bn-ox7c5). Only the launcher with the feature `second-run` has
//! this, and only programs that may leave 64 bits have that launcher. They have no
//! effects, so nothing that the first run did can be seen.
use super::{Outcome, Rejection, wire::INT_LIMIT};
use std::{io::Write, slice, sync::OnceLock};
use tessera_evaluator::second_run::{Function, Input, Plan, run};

/// What the build adds: this, then for each function that the plan needs its distance
/// from the place that holds it, in the order of `Plan::symbols`, and then the plan.
/// `second_run` in `src/native_ssa/launcher/object.rs` writes it.
#[repr(C)]
struct Head {
    plan: u64,
    functions: u64,
}

unsafe extern "C" {
    static tessera_second_run_v1: Head;
}

fn stored() -> (&'static [i32], &'static [u8]) {
    // SAFETY: the trusted compiler writes the parts together, with these lengths.
    unsafe {
        let head = &raw const tessera_second_run_v1;
        let (plan, functions) = ((*head).plan as usize, (*head).functions as usize);
        let distances = head.add(1).cast::<i32>();
        (
            slice::from_raw_parts(distances, functions),
            slice::from_raw_parts(distances.add(functions).cast(), plan),
        )
    }
}

static NAMES: OnceLock<Vec<&'static str>> = OnceLock::new();

/// Finds a function of the runtime that the program contains.
fn provider(symbol: &str) -> Option<Function> {
    let at = NAMES.get()?.iter().position(|name| *name == symbol)?;
    let distance = stored().0.get(at)?;
    let place = (distance as *const i32).cast::<u8>();
    let function = place.wrapping_offset(*distance as isize);
    // SAFETY: the linker filled in the distance to the function of this name.
    Some(unsafe { std::mem::transmute::<*const u8, Function>(function) })
}

/// The input of the program. It is read once and never changed.
static INPUT: OnceLock<String> = OnceLock::new();

pub(super) fn keep(raw: String) -> &'static str {
    INPUT.get_or_init(|| raw)
}

fn at_the_limit(rejection: &Rejection<'_>) -> bool {
    match rejection {
        Rejection::Runtime(failure) => &failure.message,
        Rejection::Static { message, .. } => *message,
        Rejection::Formatted { message, .. } => message,
    }
    .contains(INT_LIMIT)
}

/// The outcome of the second run in place of the first one's, if that stopped at 64
/// bits. A text of the program that happens to say so changes nothing: the second run
/// then ends in the same way.
#[cold]
pub(super) fn instead(first: Outcome, dims: &str) -> Outcome {
    let (Err(rejection), Some(text)) = (&first, INPUT.get()) else {
        return first;
    };
    if !at_the_limit(rejection) {
        return first;
    }
    let (functions, plan) = stored();
    let Ok(plan) = Plan::read(plan) else {
        return first;
    };
    let names = NAMES.get_or_init(|| plan.symbols().collect());
    if names.len() != functions.len() {
        return first;
    }
    let again = || run(&plan, Input { text, dims }, provider, None);
    // The stack that `tessera run` has. Its pages are used as they are needed.
    const STACK: usize = 256 << 20;
    let result = std::thread::scope(|scope| {
        let thread = std::thread::Builder::new().name("main".into());
        match thread.stack_size(STACK).spawn_scoped(scope, again) {
            // A panic ends the process, so there is always a result.
            Ok(thread) => thread.join().ok(),
            // No room under a limit on address space.
            Err(_) => Some(again()),
        }
    });
    match result {
        Some(Ok((mut output, warnings))) => {
            for warning in warnings {
                // Losing a warning must not lose the result.
                let warning = warning.replacen(':', ": warning:", 1);
                let _ = writeln!(std::io::stderr().lock(), "{warning}");
            }
            // The command prints nothing for an empty text, and else a line.
            if !output.is_empty() {
                output.push('\n');
            }
            Ok(output)
        }
        Some(Err(failure)) => Err(Rejection::Formatted {
            // The command sorts the keys.
            json: serde_json::json!(failure).to_string(),
            message: failure.to_string(),
        }),
        None => first,
    }
}

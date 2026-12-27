//! Run a program again from the start, with Ints of any size, after its native code
//! stopped at 64 bits (bn-ox7c5). This is the evaluator of `tessera run`, so the result
//! and the failure are those of `run`. Nothing calls this yet.
pub use crate::composite::scalars::library::{Function, Provider};
pub use crate::composite::scalars::stored::Damaged;
use crate::{
    ExecutionFailure, FailureClass,
    composite::scalars::{self, library, stored},
    modules::EffectBindings,
};

/// The plan that `Linked::second_run_plan` wrote when the program was built.
pub struct Plan(scalars::Plan);

impl Plan {
    /// Refuses what another source wrote, and anything damaged.
    pub fn read(bytes: &[u8]) -> Result<Self, Damaged> {
        stored::read(bytes).map(Self)
    }

    /// The functions of the runtime that the program has to contain for this. The build
    /// takes them from the same plan.
    pub fn symbols(&self) -> impl Iterator<Item = &'static str> {
        self.0.library_symbols().into_iter()
    }
}

/// What the first run got. Both texts are as the user gave them.
pub struct Input<'a> {
    pub text: &'a str,
    /// Of `--dims`.
    pub dims: &'a str,
}

/// The output and the warnings of a program. `provider` finds the functions that the
/// native program contains. A program with effects gets them through `host`.
pub fn run(
    plan: &Plan,
    input: Input<'_>,
    provider: Provider,
    host: Option<&mut EffectBindings<'_>>,
) -> Result<(String, Vec<String>), ExecutionFailure> {
    library::provide(provider, plan.symbols()).map_err(|why| {
        // Before the first step, so nothing has happened yet.
        ExecutionFailure::new(FailureClass::ResourceLimit, "second run", why)
    })?;
    let Input { text, dims } = input;
    if dims.is_empty() {
        plan.0.run_ordered(text, false, host, false, true)
    } else {
        plan.0.run_dims(text, dims, false)
    }
}

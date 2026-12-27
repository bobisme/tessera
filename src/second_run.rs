//! Run a program again from the start, with Ints of any size, after its native code
//! stopped at 64 bits (bn-ox7c5). This is the evaluator of `tessera run`, so the result
//! and the failure are those of `run`. Nothing calls this yet.
pub use crate::composite::scalars::library::{Function, SYMBOLS, Table};
use crate::{
    ExecutionFailure, FailureClass,
    composite::{Program, scalars::library},
    modules::EffectBindings,
    vector_input,
};

/// What the first run got. Both texts are as the user gave them.
pub struct Input<'a> {
    pub text: &'a str,
    /// Of `--dims`.
    pub dims: &'a str,
}

/// The output and the warnings of `program`. `table` has the functions that the native
/// program contains for it. A program with effects gets them through `host`.
pub fn run(
    program: &Program,
    input: Input<'_>,
    table: Table,
    host: Option<&mut EffectBindings<'_>>,
) -> Result<(String, Vec<String>), ExecutionFailure> {
    library::provide(table);
    let Input { text, dims } = input;
    if let Some(plan) = program.scalar_plan() {
        return if dims.is_empty() {
            plan.run_ordered(text, false, host, false, true)
        } else {
            plan.run_dims(text, dims, false)
        };
    }
    let refuse = |why| program.input_refusal(why);
    let axes = program.input_axes();
    let axes: Vec<Vec<_>> = (axes.iter())
        .map(|axes| axes.iter().map(String::as_str).collect())
        .collect();
    let axes: Vec<_> = axes.iter().map(Vec::as_slice).collect();
    let (text, dims) = match vector_input::list_cells(text, &axes, dims) {
        Some(list) => list.map_err(refuse)?,
        None => (text.to_owned(), dims.to_owned()),
    };
    // Native code read these before, so they are whole numbers of 64 bits. An array
    // program over F32 or F64 has no Int that could be larger.
    let cells = text.split_whitespace().map(|word| {
        word.parse::<i64>().map_err(|_| {
            let why = format!("expected Int, got '{word}'");
            ExecutionFailure::new(FailureClass::Precondition, "input", why)
        })
    });
    let cells = cells.collect::<Result<Vec<_>, _>>()?;
    let output = if program.array_inputs() {
        program.run_dims_with_failure(&cells, &dims, false)?
    } else {
        vector_input::check_dims(cells.len(), &axes, &dims).map_err(refuse)?;
        program.run_with_failure(&cells, false)?
    };
    Ok((output, vec![]))
}

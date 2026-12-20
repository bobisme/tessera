//! Infer a common start time and an unobserved event from two timestamps.
use tessera::bounds::{BoundsPlan, Difference, Slot::*};

fn main() -> Result<(), String> {
    let rule = |from, to, min, max| Difference { from, to, min, max };
    let plan = BoundsPlan::compile(
        2,
        4,
        &[
            rule(Output(0), Output(1), 1, 3),
            rule(Output(0), Output(2), 4, 6),
            rule(Output(0), Output(3), 2, 2),
            rule(Input(0), Output(1), 0, 0),
            rule(Input(1), Output(2), 0, 0),
        ],
    )?;
    println!("{:?}: [start, first, second, missing]", plan.strategy());
    for times in [[10, 15], [10, 13], [10, 16]] {
        println!("{times:?} → {:?}", plan.run(&times)?);
    }
    Ok(())
}

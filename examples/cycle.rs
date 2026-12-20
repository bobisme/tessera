//! Two successive delays and an independent limit on their total.
use tessera::bounds::{BoundsPlan, Difference, Slot::*};

fn main() -> Result<(), String> {
    let rule = |from, to, min, max| Difference { from, to, min, max };
    let plan = BoundsPlan::compile(
        2,
        3,
        &[
            rule(Input(0), Output(0), 0, 0),
            rule(Output(0), Output(1), 1, 3),
            rule(Output(1), Output(2), 1, 3),
            rule(Output(0), Output(2), 2, 4),
            rule(Input(1), Output(2), 0, 0),
        ],
    )?;
    println!("{:?}", plan.strategy());
    for end in [12, 14, 15] {
        println!("10 to {end}: {:?}", plan.run(&[10, end])?);
    }
    Ok(())
}

use tessera::bounds::{BoundsProgram, Difference, Slot::*};

fn main() -> Result<(), String> {
    // Two appointments between a known opening time and a deadline.
    let schedule = BoundsProgram::compile(
        2,
        2,
        &[
            Difference {
                from: Input(0),
                to: Output(0),
                min: 2,
                max: 5,
            },
            Difference {
                from: Output(0),
                to: Output(1),
                min: 3,
                max: 6,
            },
            Difference {
                from: Output(1),
                to: Input(1),
                min: 1,
                max: 4,
            },
        ],
    )?;
    for x in [[10, 16], [10, 19], [10, 15]] {
        eprintln!("{x:?} → {:?}", schedule.run(&x)?);
    }
    print!("{}", schedule.lean());
    Ok(())
}

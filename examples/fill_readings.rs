//! Fill missing readings when each step increases by zero, one or two.
use tessera::bounds::{Answer, scan};

fn main() -> Result<(), String> {
    let windows = std::env::args()
        .skip(1)
        .map(|arg| {
            if arg == "_" {
                Ok((i64::MIN, i64::MAX))
            } else {
                arg.parse::<i64>()
                    .map(|v| (v, v))
                    .map_err(|_| format!("expected integer or _, got {arg}"))
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    let steps = vec![(0, 2); windows.len().saturating_sub(1)];
    match scan(&windows, &steps)? {
        Answer::Impossible => println!("No sequence satisfies the step limits."),
        Answer::Unique(values) => println!("Unique: {values:?}"),
        Answer::Ambiguous { lower, upper, ask } => {
            println!("Lowest:  {lower:?}\nHighest: {upper:?}");
            println!(
                "Reading {} can range from {} to {}.",
                ask + 1,
                lower[ask],
                upper[ask]
            );
        }
    }
    Ok(())
}

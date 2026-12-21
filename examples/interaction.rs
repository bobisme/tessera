//! cargo run --example interaction -- --lean | lean --stdin
use tessera::indexed::InteractionLaw;

fn main() -> Result<(), String> {
    // Explicit approval: zero base scores and background-independent
    // interactions. A two-element score grows one unit per unit of gap.
    let plan = InteractionLaw::Stable.synthesize(&[(0, 1)])?.unwrap();
    if std::env::args().nth(1).as_deref() == Some("--lean") {
        print!("{}", plan.lean()?);
        return Ok(());
    }
    let xs = [7, -2, 7, 3];
    let rows = plan.contributions(&xs).ok_or("contribution overflow")?;
    let total = plan.total(&xs).ok_or("total overflow")?;
    println!("values: {xs:?}\ncontributions: {rows:?}\ntotal: {total}");
    Ok(())
}

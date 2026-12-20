use tessera::indexed::{GapProperties, GapSolutions};

fn main() -> Result<(), String> {
    // A cost capped at ten, rising by at most two per step, reaches ten
    // at distance eight. Is there a grace period?
    let rules = GapProperties::new(2, 10, &[(8, 10)])?;
    let GapSolutions::Ambiguous {
        lower,
        upper,
        distance,
    } = rules.solve()?
    else {
        unreachable!()
    };
    eprintln!(
        "At distance {distance}, both {} and {} are allowed.",
        lower
            .predict(&[0, distance])
            .ok_or("lower bound overflow")?,
        upper
            .predict(&[0, distance])
            .ok_or("upper bound overflow")?
    );
    // Explicit additional requirement: distances through three are free.
    assert_eq!(distance, 3);
    let approved = GapProperties::new(2, 10, &[(8, 10), (distance, 0)])?;
    eprintln!("Earlier upper curve: {:?}", approved.violation(&upper)?);
    let GapSolutions::Unique(law) = approved.solve()? else {
        unreachable!()
    };
    eprintln!("Unique changes: {:?}", law.hinges());
    print!("{}", approved.lean_unique()?);
    Ok(())
}

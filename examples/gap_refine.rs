//! Discover a local change in rates hidden from distant observations.
use tessera::indexed::GapLaw;

fn main() -> Result<(), String> {
    // The oracle adds a surcharge only at distance 86.
    let read = |xs: &[i64]| {
        let mut sum = 0i128;
        for (i, &x) in xs.iter().enumerate() {
            for &y in &xs[..i] {
                let d = i128::from(x.abs_diff(y));
                sum += 2 * d + if d == 86 { 2 } else { 0 };
            }
        }
        i64::try_from(sum).map_err(|_| "oracle overflow".to_string())
    };
    // The checker sees the independent specification. The search only
    // receives one failing distance at a time.
    let bands = [(0, 2), (85, 4), (86, 0), (87, 2)];
    let search = GapLaw::refine(128, read, |law| {
        let next = law.challenge_bands(&bands)?;
        eprintln!("{:?}  {:?}  challenge: {next:?}", law.shape(), law.hinges());
        Ok(next)
    })?;
    let law = search.conjecture.ok_or("no fit")?;
    eprintln!("{} observations", search.observations);
    print!("{}", law.lean_bands(&bands)?);
    Ok(())
}

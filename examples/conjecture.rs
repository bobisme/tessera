//! cargo run --example conjecture -- [--pairwise [--lean]]
use tessera::indexed::LawBook;

// Generate observations from the extra property and two-point consequence.
// No knowledge of moments or of the implementation to be discovered.
fn value(xs: &[i64]) -> Result<i64, String> {
    match xs {
        [] | [_] => Ok(0),
        [a, b] => b
            .checked_sub(*a)
            .and_then(|x| x.checked_pow(2))
            .ok_or("difference overflow".into()),
        [a, _, rest @ ..] => {
            let mut without_b = vec![*a];
            without_b.extend_from_slice(rest);
            let left = value(&without_b)?;
            let right = value(&xs[1..])?;
            let background = value(rest)?;
            let interaction = value(&xs[..2])?;
            i64::try_from(left as i128 + right as i128 - background as i128 + interaction as i128)
                .map_err(|_| "score overflow".into())
        }
    }
}

fn main() -> Result<(), String> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.is_empty() {
        println!(
            "Ambiguous: both answers are permutation and translation invariant, vanish on constants, scale quadratically and give 1 on [0, 1]."
        );
        println!(
            "[0, 0, 1] → 2 or 4\nUse --pairwise only if two readings interact independently of the other readings."
        );
        return Ok(());
    }
    if args != ["--pairwise"] && args != ["--pairwise", "--lean"] {
        return Err("expected --pairwise [--lean]".into());
    }
    let search = LawBook::default().discover(64, value)?;
    let law = search.conjecture.ok_or("no conjecture")?;
    if args.len() == 2 {
        print!("{}", law.lean_spread());
        return Ok(());
    }
    println!(
        "{} observations · {} rejected candidates",
        search.observations, search.rejected
    );
    if let Some((xs, actual, predicted)) = search.witness {
        println!("Last counterexample: {xs:?} → {actual}, predicted {predicted}");
    }
    println!(
        "Conjecture: {}   (Sk = sum of kth powers)",
        law.formula().replace(" + -", " − ")
    );
    for xs in [vec![0, 0, 1], vec![-3, 2, 7, 4]] {
        let result = law.predict(&xs).ok_or("prediction overflow")?;
        assert_eq!(result, value(&xs)? as i128);
        println!("{xs:?} → {result}");
    }
    Ok(())
}

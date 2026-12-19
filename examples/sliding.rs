//! cargo run --example sliding [-- --lean | --rust]
use tessera::indexed::{Program, WindowRules};

fn main() -> Result<(), String> {
    let training = Program::parse("f(x) ← ∑i,j (x[i]²-x[i])*(x[j]²-x[j])")?;
    let mut library = WindowRules::default();
    library.learn(
        &training
            .discover_windows(256)
            .ok_or("training unsupported")?,
    );
    let rules = WindowRules::load(&library.save())?;

    let target = Program::parse("f(x) ← ∑i,j x[i]*x[j]*(x[i]-x[i]²)*(x[j]-x[j]²)")?;
    let cold = target.discover_windows(1).ok_or("target unsupported")?;
    let learned = target
        .search_windows(1, &rules)
        .ok_or("target unsupported")?;
    match std::env::args().nth(1).as_deref() {
        Some("--lean") => print!("{}", learned.lean()?),
        Some("--rust") => print!("{}", learned.rust()),
        None => {
            println!("Without prior experience\n{}\n", cold.explain());
            println!("With learned priorities\n{}\n", learned.explain());
            let input = [2, -3, 4, -5, 6, 7];
            let actual = learned.windows(&input, 3)?;
            let expected = input
                .windows(3)
                .map(|w| target.reference(w).map(|v| v[0]))
                .collect::<Result<Vec<_>, _>>()?;
            assert_eq!(actual, expected);
            println!("Width 3 · {input:?} → {actual:?}");
        }
        _ => return Err("expected --lean or --rust".into()),
    }
    Ok(())
}

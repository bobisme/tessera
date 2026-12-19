//! cargo run --example domain [-- --lean | --rust]
use tessera::indexed::Program;
fn main() -> Result<(), String> {
    let p = Program::parse("f(x) ← ∑i,j x[i]²*x[j]²")?;
    let plan = p.domain_windows(-3, 3, 23).ok_or("unsupported domain")?;
    match std::env::args().nth(1).as_deref() {
        Some("--lean") => print!("{}", plan.lean()?),
        Some("--rust") => print!("{}", plan.rust()),
        None => {
            println!("{}", plan.explain());
            let xs = (0..27).map(|i| i % 7 - 3).collect::<Vec<_>>();
            let expected = xs
                .windows(23)
                .map(|x| p.reference(x).map(|v| v[0]))
                .collect::<Result<Vec<_>, _>>()?;
            for rep in plan.candidates() {
                let answers = plan.run(rep, &xs)?;
                assert_eq!(answers, expected);
                println!("{rep:?}: {answers:?}");
            }
        }
        _ => return Err("expected --lean or --rust".into()),
    }
    Ok(())
}

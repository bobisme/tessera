//! cargo run --example domain -- [FILE LO HI WIDTH] [--run | --lean | --rust]
use tessera::indexed::Program;
fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1).collect::<Vec<_>>();
    let mode = if args.last().is_some_and(|s| s.starts_with("--")) {
        args.pop()
    } else {
        None
    };
    let (source, lo, hi, width) = match args.as_slice() {
        [] => ("f(x) ← ∑i,j x[i]²*x[j]²".into(), -3, 3, 23),
        [file, lo, hi, w] => (
            std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?,
            lo.parse().map_err(|_| "invalid lower bound")?,
            hi.parse().map_err(|_| "invalid upper bound")?,
            w.parse().map_err(|_| "invalid width")?,
        ),
        _ => return Err("expected FILE LO HI WIDTH".into()),
    };
    let p = Program::parse(&source)?;
    let plan = p
        .domain_windows(lo, hi, width)
        .ok_or("unsupported or unsafe domain")?;
    match mode.as_deref() {
        Some("--lean") => print!("{}", plan.lean()?),
        Some("--rust") => print!("{}", plan.rust()),
        Some("--run") => {
            let input = std::io::read_to_string(std::io::stdin()).map_err(|e| e.to_string())?;
            let xs = input
                .split_whitespace()
                .map(|s| {
                    s.parse::<i64>()
                        .map_err(|_| format!("invalid integer: {s}"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            println!("{:?}", plan.windows(&xs)?);
        }
        None if args.is_empty() => {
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
        None => println!("{}", plan.explain()),
        _ => return Err("expected --run, --lean or --rust".into()),
    }
    Ok(())
}

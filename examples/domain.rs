//! cargo run --example domain -- [FILE [LO HI] WIDTH] [--run | --lean | --rust]
//! cargo run --example domain -- FILE WIDTH --costs MODEL [--run]
use tessera::indexed::{Program, WindowCosts};
fn readings() -> Result<Vec<i64>, String> {
    std::io::read_to_string(std::io::stdin())
        .map_err(|e| e.to_string())?
        .split_whitespace()
        .map(|s| s.parse().map_err(|_| format!("invalid integer: {s}")))
        .collect()
}
fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1).collect::<Vec<_>>();
    let mode = if args.last().is_some_and(|s| s.starts_with("--")) {
        args.pop()
    } else {
        None
    };
    if let [file, w, flag, model] = args.as_slice()
        && flag == "--costs"
    {
        let width = w.parse::<usize>().map_err(|_| "invalid width")?;
        let p =
            Program::parse(&std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?)?;
        let costs = WindowCosts::load(
            &std::fs::read_to_string(model).map_err(|e| format!("{model}: {e}"))?,
        )?;
        let xs = readings()?;
        return match mode.as_deref() {
            Some("--run") => {
                println!("{:?}", costs.windows(&p, &xs, width)?);
                Ok(())
            }
            None => {
                if width == 0 {
                    return Err("window width must be positive".into());
                }
                if let Some(q) = p.plan() {
                    if let Some([powers, hist, lookup]) = costs.predict(&p, &xs, width) {
                        println!(
                            "Estimated ns: powers {powers}, histogram {hist}, lookup {lookup}"
                        );
                    } else {
                        println!("No matching measurements.");
                    }
                    println!("First strategy: {:?}", costs.select(&q, &xs, width));
                } else {
                    println!("No polynomial plan; using automatic fallback.");
                }
                Ok(())
            }
            _ => Err("expected FILE WIDTH --costs MODEL [--run]".into()),
        };
    }
    let (source, width) = match args.as_slice() {
        [] => ("f(x) ← ∑i,j x[i]²*x[j]²".into(), 23),
        [file, w] | [file, _, _, w] => (
            std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?,
            w.parse().map_err(|_| "invalid width")?,
        ),
        _ => return Err("expected FILE [LO HI] WIDTH".into()),
    };
    let p = Program::parse(&source)?;
    let plan = match args.as_slice() {
        [_, _] => {
            let xs = readings()?;
            if mode.as_deref() == Some("--run") {
                println!("{:?}", p.windows(&xs, width)?);
                return Ok(());
            }
            p.infer_windows(&xs, width)
        }
        [_, lo, hi, _] => p.domain_windows(
            lo.parse().map_err(|_| "invalid lower bound")?,
            hi.parse().map_err(|_| "invalid upper bound")?,
            width,
        ),
        _ => p.domain_windows(-3, 3, width),
    }
    .ok_or("no finite specialization; use FILE WIDTH --run for automatic fallback")?;
    match mode.as_deref() {
        Some("--lean") => print!("{}", plan.lean()?),
        Some("--rust") => print!("{}", plan.rust()),
        Some("--run") => {
            println!("{:?}", plan.windows(&readings()?)?);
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

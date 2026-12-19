//! Show a distinguishing query and a refuted opening fit.
use tessera::indexed::{LawBook, Program};

fn main() -> Result<(), String> {
    let book = LawBook::load(include_str!("../performance/laws/book.json"))?;
    let pairs = book.pairs();
    let experiment = pairs.experiment()?;
    let tasks = include_str!("../performance/active/first.txt");
    for case in [6, 9] {
        let source = tasks.lines().nth(case - 1).unwrap();
        let p = Program::parse(source)?;
        let read = |xs: &[i64]| p.reference(xs).map(|v| v[0]);
        let title = if case == 6 {
            "Choosing between 12 formulas"
        } else {
            "Refuting the only fit in book A"
        };
        println!("\nCase {case} · {title}");
        for (name, result) in [
            ("Fixed", experiment.fixed(6, read)?),
            ("Active", experiment.active(6, read)?),
            ("Challenged", experiment.challenged(6, read)?),
        ] {
            println!("  {name}");
            for probe in result.probes {
                let count = probe
                    .remaining
                    .map_or("opening".into(), |n| format!("{n} left"));
                println!("    {:?} → {}  ({count})", probe.input, probe.answer);
            }
            match result.conjecture {
                None => println!("    No conjecture"),
                Some(law) => {
                    let status = if law.matches(&p) {
                        "Source match"
                    } else {
                        "Rejected by source check"
                    };
                    println!("    {status}: {}", law.formula());
                }
            }
        }
    }
    Ok(())
}

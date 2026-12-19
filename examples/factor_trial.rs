//! Controlled crossover for inferred interaction factors.
use std::{
    collections::BTreeMap, env, fs, hint::black_box, path::Path, process::Command, time::Instant,
};
use tessera::indexed::{Factor, FactorFit, LawBook, Program};

fn search(
    p: &Program,
    factors: &[&Factor],
    budget: usize,
) -> Result<(usize, Option<FactorFit>), String> {
    let mut cache = BTreeMap::new();
    for factor in factors {
        let fit = factor.discover(6, budget, |xs| {
            if let Some(&y) = cache.get(xs) {
                return Ok(y);
            }
            if cache.len() == budget {
                return Err("budget".into());
            }
            let y = p.reference(xs)?[0];
            cache.insert(xs.to_vec(), y);
            Ok(y)
        });
        match fit {
            Err(e) if e == "budget" => break,
            Err(e) => return Err(e),
            Ok(r) if r.fit.is_some() => return Ok((cache.len(), r.fit)),
            _ => {}
        }
    }
    Ok((cache.len(), None))
}

fn main() -> Result<(), String> {
    let args = env::args().collect::<Vec<_>>();
    let out = Path::new(&args[2]);
    fs::create_dir(out).unwrap();
    let a = LawBook::load(include_str!("../performance/factors/a.json"))?;
    let b = LawBook::load(include_str!("../performance/factors/b.json"))?;
    let (fa, fb, unit) = (
        a.common_factor().unwrap(),
        b.common_factor().unwrap(),
        Factor::unit(),
    );
    eprintln!("A {:?} B {:?}", fa.coefficients(), fb.coefficients());
    let (pa, pb) = (a.pairs(), b.pairs());
    println!("case\tarm\tbudget\tobservations\tsearch_ns\tstatus\tlean_ms\tformula");
    for (id, line) in fs::read_to_string(&args[1]).unwrap().lines().enumerate() {
        let p = Program::parse(line)?;
        let mut seen = BTreeMap::new();
        for budget in [11, 16, 24] {
            for arm in ["pairA", "pairB", "unit", "A", "B", "AB", "BA"] {
                let run = || {
                    if arm.starts_with("pair") {
                        let index = if arm == "pairA" { &pa } else { &pb };
                        let r = index.discover(budget, |xs| p.reference(xs).map(|v| v[0]))?;
                        return Ok::<_, String>((r.observations, r.conjecture, None));
                    }
                    let factors = match arm {
                        "unit" => &[&unit][..],
                        "A" => &[&fa],
                        "B" => &[&fb],
                        "AB" => &[&fa, &fb],
                        _ => &[&fb, &fa],
                    };
                    let (n, fit) = search(&p, factors, budget)?;
                    Ok((n, fit.as_ref().map(|r| r.law.clone()), fit))
                };
                let (n, law, fit) = run()?;
                assert!(n <= budget);
                let start = Instant::now();
                for _ in 0..50 {
                    black_box(run()?);
                }
                let ns = start.elapsed().as_nanos() / 50;
                print!("{}\t{arm}\t{budget}\t{n}\t{ns}\t", id + 1);
                let Some(law) = law else {
                    println!("none\t-\t-");
                    continue;
                };
                let Some(plan) = law.compile(&p) else {
                    println!("mismatch\t-\t{}", law.formula());
                    continue;
                };
                let proof = match fit {
                    Some(f) => f.lean(&p)?,
                    None => law.lean(&p)?,
                };
                let (ok, ms) = if let Some(&ok) = seen.get(&proof) {
                    (ok, "same".into())
                } else {
                    let path = out.join(format!("Case{}_{arm}{budget}.lean", id + 1));
                    fs::write(&path, &proof).unwrap();
                    let start = Instant::now();
                    let result = Command::new("timeout")
                        .args(["30", "lean", "-DwarningAsError=true"])
                        .arg(&path)
                        .output()
                        .unwrap();
                    let ok = result.status.success();
                    let ms = start.elapsed().as_millis().to_string();
                    if !ok {
                        fs::write(
                            path.with_extension("log"),
                            [result.stdout, result.stderr].concat(),
                        )
                        .unwrap();
                    }
                    seen.insert(proof, ok);
                    (ok, ms)
                };
                let xs = (-3..=3).cycle().take(64).collect::<Vec<_>>();
                assert_eq!(
                    plan.fast(&xs).unwrap_or_else(|| p.reference(&xs).unwrap()),
                    p.reference(&xs)?
                );
                println!(
                    "{}\t{ms}\t{}",
                    if ok { "pass" } else { "proof-failed" },
                    law.formula()
                );
            }
        }
    }
    Ok(())
}

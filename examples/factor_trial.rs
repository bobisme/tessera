//! Controlled crossover for inferred interaction factors.
use std::{
    collections::BTreeMap, env, fs, hint::black_box, path::Path, process::Command, time::Instant,
};
use tessera::indexed::{Factor, FactorIndex, LawBook, Program};

fn prepare<'a>(name: &str, factors: &[&'a Factor]) -> Result<FactorIndex<'a>, String> {
    let mut times = vec![];
    for _ in 0..11 {
        let start = Instant::now();
        let index = FactorIndex::new(factors, 6)?;
        times.push(start.elapsed().as_nanos());
        black_box(index);
    }
    times.sort_unstable();
    eprintln!("{name} preparation {} ns", times[5]);
    FactorIndex::new(factors, 6)
}

fn mixed(extra: &[usize]) -> Result<Vec<Factor>, String> {
    let mut shapes = Vec::new();
    for text in [
        include_str!("../performance/factors/a.json"),
        include_str!("../performance/factors/b.json"),
        include_str!("../performance/laws/book.json"),
        include_str!("../performance/composition/book-b.json"),
    ] {
        let (_, entries): (u32, Vec<serde_json::Value>) = serde_json::from_str(text).unwrap();
        shapes.extend(entries);
    }
    shapes.sort_by_key(|s| s.to_string());
    let mut book = LawBook::load(&serde_json::to_string(&(1, shapes)).unwrap())?;
    for &case in extra {
        let source = include_str!("../performance/factors/first.txt")
            .lines()
            .nth(case - 1)
            .unwrap();
        let p = Program::parse(source)?;
        let fit = Factor::unit()
            .discover(6, 18, |xs| p.reference(xs).map(|v| v[0]))?
            .fit
            .unwrap();
        assert!(book.learn(&fit.law, &p)?);
    }
    assert!(book.common_factor().is_none());
    let start = Instant::now();
    let groups = book.factor_families();
    eprintln!("extra {extra:?}, {} ns", start.elapsed().as_nanos());
    for g in &groups {
        eprintln!("  {:?} entries {:?}", g.factor.coefficients(), g.members);
    }
    Ok(groups
        .into_iter()
        .map(|g| g.factor)
        .filter(|f| f.coefficients().len() <= 7)
        .collect())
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
    let shared = args.get(3).is_some_and(|s| s == "shared");
    let routing = shared || args.get(3).is_some_and(|s| s == "routing");
    let prepared = args.get(3).is_some_and(|s| s == "prepared");
    let groups = prepared || args.get(3).is_some_and(|s| s == "groups");
    let mut arms: BTreeMap<&str, Vec<&Factor>> = BTreeMap::new();
    let (base, control, added);
    if groups || routing {
        base = mixed(&[])?;
        control = mixed(&[1, 7])?;
        added = mixed(&[13, 14])?;
        arms.insert("base", base.iter().collect());
        arms.insert("control", control.iter().collect());
        arms.insert("added", added.iter().collect());
        arms.insert("first", added.iter().take(1).collect());
        arms.insert("fallback", added.iter().chain([&unit]).collect());
    }
    let indexes = if prepared || routing {
        Some([
            prepare("unit", &[&unit])?,
            prepare("fallback", &arms["fallback"])?,
        ])
    } else {
        None
    };
    let routers = if routing {
        let index = &indexes.as_ref().unwrap()[1];
        let cold = index.router();
        let mut learned = index.router();
        let mut elapsed = 0;
        for line in include_str!("../performance/groups/first.txt").lines() {
            let p = Program::parse(line)?;
            let start = Instant::now();
            learned.learn(&p)?;
            elapsed += start.elapsed().as_nanos();
        }
        eprintln!("training {elapsed} ns");
        for (f, n) in learned.ranking() {
            eprintln!("{:?} hits {n}", f.coefficients());
        }
        Some((cold, learned))
    } else {
        None
    };
    let common = if shared {
        let start = Instant::now();
        let index = FactorIndex::shared(&arms["fallback"], 6)?;
        eprintln!("shared preparation {} ns", start.elapsed().as_nanos());
        Some(index)
    } else {
        None
    };
    let names: &[&str] = if shared {
        &["fallback", "both", "shared", "fixed", "adaptive"]
    } else if routing {
        &["unit", "fallback", "screen", "rank", "both"]
    } else if prepared {
        &["unit", "fallback"]
    } else if groups {
        &[
            "AB", "unit", "base", "control", "added", "first", "fallback",
        ]
    } else {
        &["pairA", "pairB", "unit", "A", "B", "AB", "BA"]
    };
    let extra = if prepared {
        "\tprepared_ns"
    } else if shared {
        "\ttrace"
    } else {
        ""
    };
    println!("case\tarm\tbudget\tobservations\tsearch_ns{extra}\tstatus\tlean_ms\tformula");
    for (id, line) in fs::read_to_string(&args[1]).unwrap().lines().enumerate() {
        let p = Program::parse(line)?;
        let mut seen = BTreeMap::new();
        for budget in [11, 16, 24] {
            for &arm in names {
                let run = |reuse: bool, mut trace: Option<&mut Vec<Vec<i64>>>| {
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
                        "BA" => &[&fb, &fa],
                        "screen" | "rank" | "both" | "shared" | "fixed" | "adaptive" => {
                            arms["fallback"].as_slice()
                        }
                        _ => arms[arm].as_slice(),
                    };
                    let oracle = |xs: &[i64]| {
                        if let Some(t) = &mut trace {
                            t.push(xs.to_vec());
                        }
                        p.reference(xs).map(|v| v[0])
                    };
                    let r = if let Some((cold, learned)) = &routers {
                        match arm {
                            "shared" => common.as_ref().unwrap().discover(budget, oracle)?,
                            "fixed" => common.as_ref().unwrap().fixed(budget, oracle)?,
                            "adaptive" => common.as_ref().unwrap().adaptive(budget, oracle)?,
                            "screen" => cold.discover(budget, oracle)?,
                            "rank" => learned.ranked(budget, oracle)?,
                            "both" => learned.discover(budget, oracle)?,
                            _ => indexes.as_ref().unwrap()[usize::from(arm == "fallback")]
                                .discover(budget, oracle)?,
                        }
                    } else if reuse {
                        indexes.as_ref().unwrap()[usize::from(arm == "fallback")]
                            .discover(budget, oracle)?
                    } else {
                        Factor::discover_any(factors, 6, budget, oracle)?
                    };
                    Ok((r.observations, r.fit.as_ref().map(|r| r.law.clone()), r.fit))
                };
                let mut trace = vec![];
                let result = run(false, shared.then_some(&mut trace))?;
                if prepared {
                    assert_eq!(result, run(true, None)?);
                }
                let (n, law, fit) = result;
                assert!(n <= budget);
                let mut times = [vec![], vec![]];
                for round in 0..if prepared || routing { 11 } else { 1 } {
                    for j in 0..if prepared { 2 } else { 1 } {
                        let i = if prepared { (round + j) % 2 } else { 0 };
                        let start = Instant::now();
                        for _ in 0..50 {
                            black_box(run(i == 1, None)?);
                        }
                        times[i].push(start.elapsed().as_nanos() / 50);
                    }
                }
                print!("{}\t{arm}\t{budget}\t{n}\t", id + 1);
                for mut samples in times.into_iter().filter(|s| !s.is_empty()) {
                    samples.sort_unstable();
                    print!("{}\t", samples[samples.len() / 2]);
                }
                if shared {
                    assert_eq!(trace.len(), n);
                    print!("{}\t", serde_json::to_string(&trace).unwrap());
                }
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

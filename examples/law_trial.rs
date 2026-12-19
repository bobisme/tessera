//! Calibrate a book or score a file of independently supplied indexed tasks.
use std::{env, fs, hint::black_box, path::Path, process::Command, time::Instant};
use tessera::indexed::{LawBook, Program};

fn main() -> Result<(), String> {
    let args = env::args().collect::<Vec<_>>();
    let train = args[1] == "train";
    let structural = args[1] == "structure";
    let challenge = args[1] == "challenge";
    let active = args[1] == "active" || challenge;
    let compose = args[1] == "compose" || active;
    assert!(train || structural || compose || args[1] == "exam");
    let out = Path::new(&args[3]);
    fs::create_dir(out).unwrap();
    let mut book = if train {
        LawBook::default()
    } else {
        LawBook::load(&fs::read_to_string(&args[4]).unwrap())?
    };
    let cold = LawBook::default();
    let second = if compose {
        LawBook::load(&fs::read_to_string(&args[5]).unwrap())?
    } else {
        LawBook::default()
    };
    let first = if compose {
        LawBook::load(&book.save())?
    } else {
        LawBook::default()
    };
    let start = Instant::now();
    let left = first.pairs();
    let left_ns = start.elapsed().as_nanos();
    let start = Instant::now();
    let right = second.pairs();
    let right_ns = start.elapsed().as_nanos();
    if compose {
        eprintln!(
            "A: {} patterns in {left_ns} ns\nB: {} patterns in {right_ns} ns",
            left.patterns(),
            right.patterns()
        );
    }
    let experiments = if active {
        let start = Instant::now();
        let a = left.experiment()?;
        eprintln!("A opening and ranking: {} ns", start.elapsed().as_nanos());
        let start = Instant::now();
        let b = right.experiment()?;
        eprintln!("B opening and ranking: {} ns", start.elapsed().as_nanos());
        Some((a, b))
    } else {
        None
    };
    let cases = fs::read_to_string(&args[2]).unwrap();
    let extra = if structural {
        "\tdegree"
    } else if compose {
        "\tparts"
    } else {
        ""
    };
    if active {
        println!(
            "case\tarm\tbudget\tobservations\ttrace\tsearch_ns\tstatus\tlean_ms\trun_ns\tformula"
        );
    } else {
        println!(
            "case\tarm\tbudget\tobservations\ttransfer\trejected{extra}\tsearch_ns\tstatus\tlean_ms\trun_ns\tformula"
        );
    }
    for (id, source) in cases.lines().enumerate() {
        let p = Program::parse(source)?;
        let xs = (0..256)
            .map(|i| (i * 17 + i * i * 3) % 7 - 3)
            .collect::<Vec<i64>>();
        let expected = p.reference(&xs)?;
        let arms = if train {
            &[("train", 64)][..]
        } else if challenge {
            &[
                ("activeA", 6),
                ("challengeA", 6),
                ("activeB", 6),
                ("challengeB", 6),
            ][..]
        } else if active {
            &[
                ("pairA", 6),
                ("fixedA", 6),
                ("activeA", 6),
                ("pairB", 6),
                ("fixedB", 6),
                ("activeB", 6),
            ][..]
        } else if compose {
            &[
                ("forced", 16),
                ("singleA", 16),
                ("singleB", 16),
                ("pairA", 16),
                ("pairB", 16),
                ("forced", 64),
                ("singleA", 64),
                ("singleB", 64),
                ("pairA", 64),
                ("pairB", 64),
            ][..]
        } else if structural {
            &[
                ("cold", 16),
                ("warm", 16),
                ("forced", 16),
                ("structure", 16),
                ("cold", 64),
                ("warm", 64),
                ("forced", 64),
                ("structure", 64),
            ][..]
        } else {
            &[("cold", 16), ("warm", 16), ("cold", 64), ("warm", 64)][..]
        };
        let mut seen = Vec::new();
        for &(arm, budget) in arms {
            let discover = || {
                let oracle = |x: &[i64]| p.reference(x).map(|v| v[0]);
                match arm {
                    "pairA" => left.discover(budget, oracle),
                    "pairB" => right.discover(budget, oracle),
                    "singleA" => first.discover_structured(budget, oracle),
                    "singleB" => second.discover_structured(budget, oracle),
                    "forced" => cold.discover_homogeneous_first(budget, oracle),
                    "structure" => book.discover_structured(budget, oracle),
                    "warm" => book.discover(budget, oracle),
                    _ => cold.discover(budget, oracle),
                }
            };
            let law = if let Some((a, b)) = &experiments
                && !arm.starts_with("pair")
            {
                let e = if arm.ends_with('A') { a } else { b };
                let query = || {
                    let oracle = |x: &[i64]| p.reference(x).map(|v| v[0]);
                    if arm.starts_with("active") {
                        e.active(budget, oracle)
                    } else if arm.starts_with("challenge") {
                        e.challenged(budget, oracle)
                    } else {
                        e.fixed(budget, oracle)
                    }
                };
                let result = query()?;
                let time = Instant::now();
                for _ in 0..50 {
                    black_box(query()?);
                }
                let ns = time.elapsed().as_nanos() / 50;
                let trace = result
                    .probes
                    .iter()
                    .map(|p| (&p.input, p.answer, p.remaining))
                    .collect::<Vec<_>>();
                print!(
                    "{}\t{arm}\t{budget}\t{}\t{}\t{ns}\t",
                    id + 1,
                    trace.len(),
                    serde_json::to_string(&trace).unwrap()
                );
                result.conjecture
            } else {
                let report = discover()?;
                let time = Instant::now();
                for _ in 0..50 {
                    black_box(discover()?);
                }
                let ns = time.elapsed().as_nanos() / 50;
                let degree = if structural {
                    format!("\t{}", report.homogeneous_degree.unwrap_or_default())
                } else if compose {
                    format!(
                        "\t{}",
                        report
                            .composition
                            .map_or("-".to_string(), |[(a, i), (b, j)]| format!(
                                "{a}*{i},{b}*{j}"
                            ))
                    )
                } else {
                    String::new()
                };
                if active {
                    print!(
                        "{}\t{arm}\t{budget}\t{}\t-\t{ns}\t",
                        id + 1,
                        report.observations
                    );
                } else {
                    print!(
                        "{}\t{arm}\t{budget}\t{}\t{}\t{}{degree}\t{ns}\t",
                        id + 1,
                        report.observations,
                        report.transferred,
                        report.rejected
                    );
                }
                report.conjecture
            };
            let Some(law) = law else {
                println!("none\t-\t-\t-");
                continue;
            };
            let Some(plan) = law.compile(&p) else {
                println!("mismatch\t-\t-\t{}", law.formula());
                continue;
            };
            let proof = law.lean(&p)?;
            let (ok, ms) = if let Some((_, ok)) = seen.iter().find(|(text, _)| text == &proof) {
                (*ok, "same".to_string())
            } else {
                let path = out.join(format!("Proof{}_{arm}{budget}.lean", id + 1));
                fs::write(&path, &proof).unwrap();
                let time = Instant::now();
                let result = Command::new("timeout")
                    .args(["30", "lean", "-DwarningAsError=true"])
                    .arg(&path)
                    .output()
                    .unwrap();
                let ms = time.elapsed().as_millis();
                let ok = result.status.success();
                seen.push((proof, ok));
                if !ok {
                    fs::write(
                        path.with_extension("log"),
                        [result.stdout, result.stderr].concat(),
                    )
                    .unwrap();
                }
                (ok, ms.to_string())
            };
            if !ok {
                println!("proof-failed\t{ms}\t-\t{}", law.formula());
                if train {
                    return Err("training proof failed".into());
                }
                continue;
            }
            let run = || {
                plan.fast(black_box(&xs))
                    .unwrap_or_else(|| p.reference(&xs).unwrap())
            };
            assert_eq!(run(), expected);
            let start = Instant::now();
            for _ in 0..100 {
                black_box(run());
            }
            let run_ns = start.elapsed().as_nanos() / 100;
            println!("pass\t{ms}\t{run_ns}\t{}", law.formula());
            if train {
                book.learn(&law, &p)?;
            }
        }
    }
    if train {
        fs::write(out.join("book.json"), book.save()).unwrap();
    }
    Ok(())
}

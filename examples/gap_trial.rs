//! Frozen nonpolynomial discovery trial. See performance/gaps.
use std::{env, fs, hint::black_box, path::Path, process::Command, time::Instant};
use tessera::indexed::GapLaw;
type Bands = Vec<(i64, i64)>;

fn direct(xs: &[i64], bands: &Bands) -> i128 {
    let mut sum = 0i128;
    for (i, &x) in xs.iter().enumerate() {
        for &y in &xs[..i] {
            let d = i128::from(x.abs_diff(y));
            for (k, &(start, rate)) in bands.iter().enumerate() {
                let end = bands.get(k + 1).map_or(d, |b| d.min(b.0.into()));
                sum += i128::from(rate) * (end - i128::from(start)).max(0);
            }
        }
    }
    sum
}

// Hand-written prefix sums and binary search with known breakpoints.
fn binary(xs: &[i64], bands: &Bands) -> i128 {
    let mut ys = xs.to_vec();
    ys.sort_unstable();
    let mut sums = Vec::with_capacity(xs.len() + 1);
    sums.push(0i128);
    for &y in &ys {
        sums.push(sums.last().unwrap() + i128::from(y));
    }
    let mut total = 0;
    let mut previous = 0;
    for &(start, rate) in bands {
        for &x in &ys {
            let cut = i128::from(x) - i128::from(start);
            let n = ys.partition_point(|&y| i128::from(y) < cut);
            total += i128::from(rate - previous) * (cut * n as i128 - sums[n]);
        }
        previous = rate;
    }
    total
}

fn time(mut f: impl FnMut() -> i128, reps: u32) -> u128 {
    let mut ns = [0; 9];
    for sample in &mut ns {
        let start = Instant::now();
        for _ in 0..reps {
            black_box(f());
        }
        *sample = start.elapsed().as_nanos() / u128::from(reps);
    }
    ns.sort_unstable();
    ns[4]
}

fn main() -> Result<(), String> {
    let args = env::args().collect::<Vec<_>>();
    let mut state = args[1].parse::<u64>().unwrap();
    let mut draw = |n: i64| {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        (state >> 32) as i64 % n
    };
    let out = Path::new(&args[2]);
    fs::create_dir(out).unwrap();
    let mut tasks = vec![vec![], vec![(0, 1)], vec![(4096, 3)]];
    for count in [1, 2, 4, 8] {
        for _ in 0..3 {
            let mut starts = std::collections::BTreeSet::new();
            while starts.len() < count {
                starts.insert(1 + draw(4096));
            }
            let mut rate = draw(4);
            let mut bands = vec![(0, rate)];
            for start in starts {
                rate += 1 + draw(5);
                bands.push((start, rate));
            }
            tasks.push(bands);
        }
    }
    tasks.extend([
        vec![(0, 1), (9000, 5)],
        vec![(0, 4), (64, 1)],
        vec![(0, 2), (85, 4), (86, 0), (87, 2)],
    ]);
    let xs = (0..512).map(|_| draw(20001) - 10000).collect::<Vec<_>>();
    println!(
        "case\tbands\tbudget\tqueries\tstatus\thinges\tlean_ms\tdirect_ns\tbinary_ns\tsweep_ns"
    );
    for (id, bands) in tasks.iter().enumerate() {
        let oracle = |xs: &[i64]| {
            i64::try_from(direct(xs, bands)).map_err(|_| "oracle overflow".to_string())
        };
        let mut seen = std::collections::BTreeMap::new();
        for budget in [32, 96, 256] {
            let r = GapLaw::discover(4096, budget, oracle)?;
            print!(
                "{}\t{}\t{budget}\t{}\t",
                id + 1,
                serde_json::to_string(bands).unwrap(),
                r.observations
            );
            let Some(law) = r.conjecture else {
                println!(
                    "{}\t-\t-\t-\t-\t-",
                    if r.witness.is_some() {
                        "refuted"
                    } else {
                        "budget"
                    }
                );
                continue;
            };
            let proof = law.lean_bands(bands)?;
            let (ok, ms) = if let Some(&ok) = seen.get(&proof) {
                (ok, "same".into())
            } else {
                let path = out.join(format!("Gap{}_{budget}.lean", id + 1));
                fs::write(&path, &proof).unwrap();
                let start = Instant::now();
                let result = Command::new("timeout")
                    .args(["30", "lean", "-DwarningAsError=true"])
                    .arg(&path)
                    .output()
                    .unwrap();
                let ms = start.elapsed().as_millis().to_string();
                let ok = result.status.success();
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
            let terms = serde_json::to_string(law.hinges()).unwrap();
            if !ok {
                println!("proof-failed\t{terms}\t{ms}\t-\t-\t-");
                continue;
            }
            let expected = direct(&xs, bands);
            assert_eq!(binary(&xs, bands), expected);
            assert_eq!(law.predict(&xs), Some(expected));
            if budget == 256 {
                let mut last = 0;
                let mut slope = 0;
                let mut exhaustive = vec![];
                for k in 0..=4096 {
                    let next = oracle(&[0, k + 1])?;
                    let delta = next - last;
                    if delta != slope {
                        exhaustive.push((k, i128::from(delta - slope)));
                    }
                    slope = delta;
                    last = next;
                }
                assert_eq!(exhaustive, law.hinges());
                let a = time(|| direct(black_box(&xs), bands), 1);
                let b = time(|| binary(black_box(&xs), bands), 20);
                let c = time(|| law.predict(black_box(&xs)).unwrap(), 20);
                println!("pass\t{terms}\t{ms}\t{a}\t{b}\t{c}");
            } else {
                println!("pass\t{terms}\t{ms}\t-\t-\t-");
            }
        }
    }
    Ok(())
}

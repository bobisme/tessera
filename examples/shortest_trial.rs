//! Score held-out pair formulas. Protocol: notes/investigations/bn-2vaf/protocol.md
//! Usage: shortest_trial CASES PROOF_DIR (CASES lines are family<TAB>source).
use std::{collections::BTreeMap, env, fs, path::Path, process::Command, time::Instant};
use tessera::indexed::{Conjecture, LawBook, Program};

fn main() -> Result<(), String> {
    let args: Vec<_> = env::args().collect();
    let out = Path::new(&args[2]);
    fs::create_dir_all(out).unwrap();
    let load = |path| LawBook::load(&fs::read_to_string(path).unwrap());
    let a = load("performance/laws/book.json")?;
    let b = load("performance/composition/book-b.json")?;
    let (a, b, cold) = (a.pairs(), b.pairs(), LawBook::default());
    println!(
        "case\tfamily\tarm\tbudget\tobservations\trejected\tsearch_us\tstatus\tlean_ms\tformula"
    );
    for (id, line) in fs::read_to_string(&args[1]).unwrap().lines().enumerate() {
        let (family, source) = line.split_once('\t').unwrap();
        let p = Program::parse(source)?;
        let mut proofs = BTreeMap::new();
        for budget in [6, 11, 16, 24, 64] {
            for arm in ["cold", "bookA", "bookB", "short", "short9", "short3"] {
                let read = |xs: &[i64]| p.reference(xs).map(|v| v[0]);
                let start = Instant::now();
                let found = match arm {
                    "cold" => cold.discover_homogeneous_first(budget, read),
                    "bookA" => a.discover(budget, read),
                    "bookB" => b.discover(budget, read),
                    "short" => Conjecture::shortest(budget, 500, read),
                    "short9" => Conjecture::shortest(budget, 9, read),
                    _ => Conjecture::shortest(budget, 3, read),
                };
                let us = start.elapsed().as_micros();
                let head = format!("{}\t{family}\t{arm}\t{budget}", id + 1);
                let search = match found {
                    Ok(search) => search,
                    Err(e) => {
                        println!("{head}\t-\t-\t{us}\terror\t-\t{e}");
                        continue;
                    }
                };
                let head = format!("{head}\t{}\t{}\t{us}", search.observations, search.rejected);
                let Some(law) = search.conjecture else {
                    println!("{head}\tnone\t-\t-");
                    continue;
                };
                let formula = law.formula();
                if !law.matches(&p) {
                    println!("{head}\tWRONG\t-\t{formula}");
                    continue;
                }
                let (ok, ms) = proofs.entry(formula.clone()).or_insert_with(|| {
                    let path = out.join(format!("case{}_{budget}_{arm}.lean", id + 1));
                    fs::write(&path, law.lean(&p).unwrap()).unwrap();
                    let start = Instant::now();
                    let result = Command::new("timeout")
                        .args(["60", "lean", "-DwarningAsError=true"])
                        .arg(&path)
                        .output()
                        .unwrap();
                    (result.status.success(), start.elapsed().as_millis())
                });
                let status = if *ok { "pass" } else { "unproved" };
                println!("{head}\t{status}\t{ms}\t{formula}");
            }
        }
    }
    Ok(())
}

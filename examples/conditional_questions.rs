//! Search complete layered orders for a gap in all single-schedule proofs.
use tessera::bounds::{BoundsPlan, Difference, QuestionBook, Slot::*};

fn main() -> Result<(), String> {
    for n in 2..=8 {
        for cuts in 1usize..1 << (n - 1) {
            let level = |i: usize| (cuts & ((1 << i) - 1)).count_ones();
            let rule = |from, to| Difference {
                from,
                to,
                min: 0,
                max: 1,
            };
            let mut rules: Vec<_> = (0..n).map(|i| rule(Input(0), Output(i))).collect();
            for i in 0..n {
                for j in i + 1..n {
                    if level(j) == level(i) + 1 {
                        rules.push(rule(Output(i), Output(j)));
                    }
                }
            }
            let p = BoundsPlan::compile(1, n, &rules)?;
            let set = p
                .weighted_repair(&[0], &[])?
                .optima(&p, &[0], &[])?
                .ok_or("empty order")?;
            let Some(tree) = QuestionBook::default()
                .with_conditional_bounds()
                .recursive(&set, 0, 1)?
            else {
                continue;
            };
            let Some(pair) = tree.conditional_schedules() else {
                continue;
            };
            let valid = |r: usize| {
                set.changes_for(&(0..n).map(|i| ((r >> i) & 1) as i64).collect::<Vec<_>>())
                    .is_some()
            };
            let rows: Vec<_> = (0..1usize << n).filter(|&r| valid(r)).collect();
            let best = rows
                .iter()
                .map(|r| (0..n).filter(|i| valid(r ^ (1 << i))).count())
                .max()
                .unwrap();
            if best >= tree.depth() {
                continue;
            }
            tree.verify(&set, 0)?;
            let mut widths = vec![0; level(n - 1) as usize + 1];
            for i in 0..n {
                widths[level(i) as usize] += 1;
            }
            println!(
                "Layers {widths:?}: {} schedules, at most {best} flips, exact depth {}.",
                rows.len(),
                tree.depth()
            );
            for witness in pair {
                println!(
                    "Witness: {:?}",
                    witness.iter().map(|(_, x)| x).collect::<Vec<_>>()
                );
            }
            return Ok(());
        }
    }
    Err("no gap found".into())
}

use tessera::bounds::{BoundsPlan, Difference, QuestionBook, Slot::*};

fn main() -> Result<(), String> {
    for (layers, k) in [(4, 2), (8, 2), (16, 2), (32, 2), (16, 4), (8, 8), (64, 1)] {
        let n = layers * k;
        let rule = |from, to| Difference {
            from,
            to,
            min: 0,
            max: 1,
        };
        let mut rules: Vec<_> = (0..n).map(|i| rule(Input(0), Output(i))).collect();
        for i in 0..n - k {
            for j in (i / k + 1) * k..(i / k + 2) * k {
                rules.push(rule(Output(i), Output(j)));
            }
        }
        let p = BoundsPlan::compile(1, n, &rules)?;
        let set = p
            .weighted_repair(&[0], &[])?
            .optima(&p, &[0], &[])?
            .ok_or("no schedule")?;
        let plan = QuestionBook::default()
            .layered(&set, 0, 100_000)?
            .ok_or("no strategy")?;
        plan.verify(&set, 0)?;
        println!(
            "{layers:2} layers of {k}: {:?}, adaptive rounds: {}, questions: {}.",
            plan.bounds_by_round(),
            plan.rounds(),
            plan.depth()
        );
    }
    // Look for an uneven order where stopping at the first unchanged
    // bound would miss a stronger proof.
    for n in 4..=12 {
        for cuts in 1usize..1 << (n - 1) {
            let level = |i: usize| (cuts & ((1 << i) - 1)).count_ones() as usize;
            let rule = |from, to| Difference {
                from,
                to,
                min: 0,
                max: 1,
            };
            let mut rules: Vec<_> = (0..n).map(|i| rule(Input(0), Output(i))).collect();
            let mut widths = vec![0; level(n - 1) + 1];
            for i in 0..n {
                widths[level(i)] += 1;
                for j in i + 1..n {
                    if level(i) + 1 == level(j) {
                        rules.push(rule(Output(i), Output(j)));
                    }
                }
            }
            let p = BoundsPlan::compile(1, n, &rules)?;
            let set = p
                .weighted_repair(&[0], &[])?
                .optima(&p, &[0], &[])?
                .ok_or("no schedule")?;
            let plan = QuestionBook::default()
                .layered(&set, 0, 10000)?
                .ok_or("no strategy")?;
            if plan.bounds_by_round().windows(2).any(|w| w[0] == w[1]) {
                println!(
                    "Delayed improvement: {widths:?} gives {:?}.",
                    plan.bounds_by_round()
                );
                if let Some((i, bounds)) = plan.refutation(1) {
                    println!("Ask output {i} first: remaining single-schedule bounds {bounds:?}.");
                }
                return Ok(());
            }
        }
    }
    Ok(())
}

//! Sparse height-four orders with a fixed interior and growing outer layers.
use tessera::bounds::{BoundsPlan, Difference, QuestionBook, Slot::*};

fn main() -> Result<(), String> {
    let book = QuestionBook::default();
    for k in [2, 32, 2048] {
        let n = 2 * k + 4;
        let rule = |from, to| Difference {
            from,
            to,
            min: 0,
            max: 1,
        };
        let mut rules: Vec<_> = (0..n).map(|i| rule(Input(0), Output(i))).collect();
        for i in 0..k {
            rules.push(rule(Output(i), Output(k + i % 2)));
            rules.push(rule(Output(k + 2 + i % 2), Output(k + 4 + i)));
        }
        for (i, j) in [(0, 2), (0, 3), (1, 3)] {
            rules.push(rule(Output(k + i), Output(k + j)));
        }
        let p = BoundsPlan::compile(1, n, &rules)?;
        let set = p
            .weighted_repair(&[0], &[])?
            .optima(&p, &[0], &[])?
            .ok_or("no schedule")?;
        assert!(book.anchored(&set, 0)?.is_none());
        assert!(book.middle_first(&set, 0)?.is_none());
        let plan = book
            .internal(&set, 0, 128)?
            .ok_or("exceeded state budget")?;
        plan.verify(&set, 0)?;
        if k == 2 {
            let exact = book.recursive(&set, 0, 10000)?.ok_or("no exact tree")?;
            assert_eq!(exact.depth(), plan.depth());
        }
        println!(
            "{n} readings, {} states, {} questions, first output {}.",
            plan.states(),
            plan.depth(),
            plan.next(&[])?.ok_or("missing pivot")?.0
        );
    }
    Ok(())
}

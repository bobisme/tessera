//! Exact interviews without expanding a table of suborders.
use tessera::bounds::{BoundsPlan, Difference, QuestionBook, Slot::*};

fn main() -> Result<(), String> {
    for layers in [7usize, 8, 9, 4096] {
        let rule = |from, to| Difference {
            from,
            to,
            min: 0,
            max: 1,
        };
        let mut rules = vec![];
        let mut start = 0;
        let mut n = 0;
        for level in 0..layers {
            let end = n + if level % 2 == 0 { 2 } else { 5 };
            for j in n..end {
                rules.push(rule(Input(0), Output(j)));
                for i in start..n {
                    rules.push(rule(Output(i), Output(j)));
                }
            }
            (start, n) = (n, end);
        }
        let p = BoundsPlan::compile(1, n, &rules)?;
        let set = p
            .weighted_repair(&[-8], &[])?
            .optima(&p, &[-8], &[])?
            .ok_or("no schedules")?;
        let book = QuestionBook::default();
        let fast = book.alternating(&set, 0)?.ok_or("unexpected order")?;
        fast.verify(&set, 0)?;
        if n <= 64 {
            let exact = book.layered(&set, 0, 100_000)?.ok_or("no comparison")?;
            assert_eq!(
                (fast.depth(), fast.rounds()),
                (exact.depth(), exact.rounds())
            );
        }
        let mut answers = vec![];
        while let Some((i, values)) = fast.next(&answers)? {
            answers.push(values[usize::from(i >= 2)]);
        }
        assert_eq!(answers.len(), fast.depth());
        println!(
            "{layers:4} layers, {n:5} readings: {} questions, adaptive proof rounds: {}.",
            fast.depth(),
            fast.rounds()
        );
    }
    Ok(())
}

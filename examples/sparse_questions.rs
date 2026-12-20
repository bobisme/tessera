//! Compare sparse layers with and without shared representatives.
use tessera::bounds::{BoundsPlan, Difference, QuestionBook, Slot::*};

fn main() -> Result<(), String> {
    let book = QuestionBook::default();
    for (layers, width) in [(3, 3), (128, 32)] {
        let n = layers * width;
        let rule = |from, to| Difference {
            from,
            to,
            min: 0,
            max: 1,
        };
        let mut rules: Vec<_> = (0..n).map(|i| rule(Input(0), Output(i))).collect();
        for k in 1..layers {
            let (a, b) = ((k - 1) * width, k * width);
            for j in 0..width {
                rules.push(rule(Output(a + j), Output(b)));
                if j != 0 {
                    rules.push(rule(Output(a), Output(b + j)));
                }
            }
        }
        let p = BoundsPlan::compile(1, n, &rules)?;
        let set = p
            .weighted_repair(&[0], &[])?
            .optima(&p, &[0], &[])?
            .ok_or("no schedule")?;
        let plan = book.anchored(&set, 0)?.ok_or("no representatives")?;
        plan.verify(&set, 0)?;
        println!(
            "{n} readings: {} of {} adjacent comparisons, {} questions.",
            rules.len() - n,
            (layers - 1) * width * width,
            plan.depth()
        );
        if n == 9 {
            let tree = book.recursive(&set, 0, 10000)?.ok_or("no exact tree")?;
            assert_eq!(tree.depth(), plan.depth());
            println!(
                "{} feasible schedules (complete layers: 22).",
                tree.schedules()
            );
            for y in [[0, 1, 0, 1, 0, 0, 1, 1, 1], [0, 0, 0, 0, 1, 0, 1, 0, 0]] {
                let mut answers = vec![];
                let mut questions = vec![];
                while let Some((i, _)) = plan.next(&answers)? {
                    answers.push(y[i]);
                    questions.push(i);
                }
                assert!(set.changes_for(&y).is_some());
                println!("{y:?}: asked {questions:?}");
            }
        }
    }
    // Move two comparisons to the opposite end of the middle layer.
    let rule = |from, to| Difference {
        from,
        to,
        min: 0,
        max: 1,
    };
    let mut rules: Vec<_> = (0..9).map(|i| rule(Input(0), Output(i))).collect();
    for (i, j) in [
        (0, 3),
        (0, 4),
        (0, 5),
        (1, 3),
        (2, 3),
        (3, 6),
        (4, 6),
        (5, 6),
        (5, 7),
        (5, 8),
    ] {
        rules.push(rule(Output(i), Output(j)));
    }
    let p = BoundsPlan::compile(1, 9, &rules)?;
    let set = p
        .weighted_repair(&[0], &[])?
        .optima(&p, &[0], &[])?
        .ok_or("no schedule")?;
    assert!(book.anchored(&set, 0)?.is_none());
    let exact = book.recursive(&set, 0, 10000)?.ok_or("no exact tree")?;
    let mid = book.middle_first(&set, 0)?.ok_or("expected height three")?;
    mid.verify(&set, 0)?;
    assert_eq!(mid.depth(), exact.depth());
    println!(
        "Matched paths: {:?}, witness: {:?}",
        mid.paths().collect::<Vec<_>>(),
        mid.witness().collect::<Vec<_>>()
    );
    println!(
        "9 readings, split representatives: 10 of 18 comparisons, {} questions.",
        exact.depth()
    );
    Ok(())
}

//! Every lower reading must be at most every upper reading.
use tessera::bounds::{BoundsPlan, Difference, QuestionBook, Slot::*};

fn main() -> Result<(), String> {
    let rule = |from, to| Difference {
        from,
        to,
        min: 0,
        max: 1,
    };
    let mut rules: Vec<_> = (0..6).map(|i| rule(Input(0), Output(i))).collect();
    for i in 0..3 {
        for j in 3..6 {
            rules.push(rule(Output(i), Output(j)));
        }
    }
    let plan = BoundsPlan::compile(1, 6, &rules)?;
    let set = plan
        .weighted_repair(&[0], &[])?
        .optima(&plan, &[0], &[])?
        .ok_or("no schedules")?;
    let book = QuestionBook::all_separators();
    let initial = book.plan(&set, 0)?.interview.bounds();
    let tree = book
        .recursive(&set, 0, 1000)?
        .ok_or("no complete strategy")?;
    tree.verify(&set, 0)?;
    println!(
        "{} schedules. Initial bounds: {} to {} questions.",
        tree.schedules(),
        initial.0,
        initial.1
    );
    println!(
        "Optimal worst case: {} questions. Stored subproblems: {}.",
        tree.depth(),
        tree.states()
    );
    let mut learned = QuestionBook::default();
    if !learned.learn_hard_case(&tree) {
        return Err("expected a one-flip witness".into());
    }
    let replay = learned.plan(&set, 0)?;
    eprintln!(
        "Hard schedule (index, value): {:?}",
        replay.hard_cases[0].as_ref().ok_or("missing witness")?
    );
    let compact = learned
        .recursive(&set, 0, 0)?
        .ok_or("missing layer strategy")?;
    compact.verify(&set, 0)?;
    println!(
        "Checked shortcut: {} state, {} pivot trials.",
        compact.states(),
        compact.pivots_checked()
    );
    for y in [[1; 6], [0, 0, 0, 1, 1, 1]] {
        let mut answers = vec![];
        let mut trace = vec![];
        while let Some((i, _)) = compact.next(&answers)? {
            answers.push(y[i]);
            trace.push(format!("y[{i}]={}", y[i]));
        }
        println!("{y:?}: {}", trace.join(", "));
    }
    Ok(())
}

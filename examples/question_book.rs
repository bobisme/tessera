//! Train on three readings. Reverse the order and shift the windows at replay.
use tessera::bounds::{BoundsPlan, Difference, QuestionBook, Slot::*};

fn chain(n: usize, reversed: bool) -> Result<BoundsPlan, String> {
    let rule = |from, to| Difference {
        from,
        to,
        min: 0,
        max: 1,
    };
    let mut rules: Vec<_> = (0..n).map(|i| rule(Input(0), Output(i))).collect();
    for i in 1..n {
        let (a, b) = if reversed { (i, i - 1) } else { (i - 1, i) };
        rules.push(rule(Output(a), Output(b)));
    }
    BoundsPlan::compile(1, n, &rules)
}

fn main() -> Result<(), String> {
    let training = chain(3, false)?;
    let source = training
        .weighted_repair(&[0], &[])?
        .optima(&training, &[0], &[])?
        .ok_or("no training solution")?;
    let mut book = QuestionBook::default();
    let search = book.learn(&source, 32)?;
    println!(
        "Training: {} branches, learned splits {:?}",
        search.branches_examined,
        book.splits()
    );
    let target = chain(1023, true)?;
    let set = target
        .weighted_repair(&[50], &[])?
        .optima(&target, &[50], &[])?
        .ok_or("no target solution")?;
    println!("1,024 possible switch positions; zero search budget");
    for (name, strategy) in [
        ("Empty", QuestionBook::default()),
        ("Learned", book),
        ("Bisection", QuestionBook::bisection()),
    ] {
        let replay = strategy.plan(&set, 0)?;
        let (lo, hi) = replay.interview.bounds();
        let question = replay
            .interview
            .next_question()
            .ok_or("expected a choice")?;
        println!(
            "{name:10} worst case {lo}..={hi}, first {question:?}, search branches {}",
            replay.interview.branches_examined
        );
    }
    Ok(())
}

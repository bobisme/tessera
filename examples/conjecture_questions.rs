//! Learn a schedule from small optimal interviews, then replay it
//! on a larger block without invoking the recursive planner.
use tessera::bounds::{BoundsPlan, CutFormula, Difference, QuestionBook, QuestionTree, Slot::*};

fn layers(a: usize, b: usize, c: usize) -> Result<BoundsPlan, String> {
    let n = a + b + c;
    let rule = |from, to| Difference {
        from,
        to,
        min: 0,
        max: 1,
    };
    let mut rules: Vec<_> = (0..n).map(|i| rule(Input(0), Output(i))).collect();
    for (lower, upper) in [(0..a, a..a + b), (a..a + b, a + b..n)] {
        for i in lower {
            for j in upper.clone() {
                rules.push(rule(Output(i), Output(j)));
            }
        }
    }
    BoundsPlan::compile(1, n, &rules)
}

fn solve(a: usize, b: usize, c: usize) -> Result<QuestionTree, String> {
    let p = layers(a, b, c)?;
    let set = p
        .weighted_repair(&[0], &[])?
        .optima(&p, &[0], &[])?
        .ok_or("no schedules")?;
    QuestionBook::default()
        .recursive(&set, 0, 1000)?
        .ok_or_else(|| "no exact strategy".into())
}

fn main() -> Result<(), String> {
    let mut training = vec![solve(1, 2, 0)?];
    loop {
        let examples = training.iter().collect::<Vec<_>>();
        let Some(challenge) = CutFormula::challenge(&examples, 8, 1000)? else {
            break;
        };
        println!(
            "{:?}: generated ({}, 1, {}), {} flips, depth {}.",
            challenge.previous,
            challenge.below,
            challenge.above,
            challenge
                .previous
                .flips(&challenge.tree)
                .map_or("infeasible".into(), |n| n.to_string()),
            challenge.tree.depth()
        );
        training.push(challenge.tree);
    }
    let examples = training.iter().collect::<Vec<_>>();
    let f = CutFormula::conjecture(&examples).ok_or("no common formula")?;
    println!("Final formula: {f:?}");
    f.certify_centers()?;
    println!("Lean checked the single-center lower bound for all layer sizes.");
    let mut book = QuestionBook::default();
    book.promote(f, &examples)?;
    let mut early = QuestionBook::default();
    let initial = examples.get(..2).ok_or("missing first challenge")?;
    early.promote(
        CutFormula::conjecture(initial).ok_or("no early formula")?,
        initial,
    )?;
    for c in [1, 2] {
        let target = layers(16, 16 - c, c)?;
        let set = target
            .weighted_repair(&[50], &[])?
            .optima(&target, &[50], &[])?
            .ok_or("no target")?;
        let replay = book.plan(&set, 0)?;
        let proof = replay.boundaries[0].as_ref().ok_or("no boundary")?;
        println!(
            "32 readings ({c} upper): {} valid single flips. Baseline {:?}, early {:?}, revised {:?}.",
            proof.necessary.len(),
            set.interview(0)?.bounds(),
            early.plan(&set, 0)?.interview.bounds(),
            replay.interview.bounds()
        );
        println!(
            "First question: {:?}. Search branches: {}.",
            replay.interview.next_question(),
            replay.interview.branches_examined
        );
    }
    Ok(())
}

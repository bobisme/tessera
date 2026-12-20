//! A sequence of three binary readings can switch from zero to one only once.
use tessera::bounds::{BoundsPlan, Difference, Slot::*};

fn main() -> Result<(), String> {
    let rule = |from, to| Difference {
        from,
        to,
        min: 0,
        max: 1,
    };
    let plan = BoundsPlan::compile(
        1,
        3,
        &[
            rule(Input(0), Output(0)),
            rule(Input(0), Output(1)),
            rule(Input(0), Output(2)),
            rule(Output(0), Output(1)),
            rule(Output(1), Output(2)),
        ],
    )?;
    let set = plan
        .weighted_repair(&[0], &[])?
        .optima(&plan, &[0], &[])?
        .ok_or("no schedule")?;
    let interview = set.interview(32)?;
    let (lo, hi) = interview.bounds();
    eprintln!("Fixed questions: {:?}", interview.blocks[0].spanning);
    eprintln!("Adaptive questions in the worst case: {lo} to {hi}");
    let first = interview.next_question().ok_or("expected alternatives")?;
    eprintln!("Ask {first:?} first.");
    for v in set.range(first)? {
        let branch = set.select(first, v)?;
        let next = branch
            .interview(32)?
            .next_question()
            .ok_or("expected second question")?;
        eprintln!("  If {v}, ask {next:?}.");
    }
    print!("{}", set.lean_questions(&interview.blocks[0].spanning)?);
    Ok(())
}

//! Print all one-bound repairs and export the duration repair to Lean.
use tessera::bounds::{BoundsPlan, Difference, Limit, Slot::*};

fn main() -> Result<(), String> {
    let rule = |from, to, min, max| Difference { from, to, min, max };
    let plan = BoundsPlan::compile(
        2,
        3,
        &[
            rule(Input(0), Output(0), 0, 0),
            rule(Output(0), Output(1), 1, 3),
            rule(Output(1), Output(2), 1, 3),
            rule(Output(0), Output(2), 2, 4),
            rule(Input(1), Output(2), 0, 0),
        ],
    )?;
    let x = [10, 15];
    let conflict = plan.explain(&x)?.ok_or("expected a conflict")?;
    eprint!("{}", conflict.render(&plan, &x)?);
    eprintln!("Alternatives (no changes applied):");
    for result in conflict.repairs(&plan, &x)? {
        let r = result?;
        eprintln!(
            "  {:?}: {} -> {}  example: {:?}",
            r.side, r.before, r.after, r.witness
        );
        if r.side == Limit::Maximum(3) {
            print!("{}", r.lean(&plan, &x)?);
        }
    }
    Ok(())
}

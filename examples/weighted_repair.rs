//! Two appointments must stay four minutes apart. Both requested
//! earliest times conflict with their deadlines.
use tessera::bounds::{
    Allowance, BoundsPlan, Choice, Difference, Limit::*, Slot::*, WeightedRepair,
};

fn main() -> Result<(), String> {
    let rule = |from, to, min, max| Difference { from, to, min, max };
    let plan = BoundsPlan::compile(
        1,
        2,
        &[
            rule(Input(0), Output(0), 5, 20),
            rule(Input(0), Output(0), 0, 2),
            rule(Input(0), Output(1), 9, 20),
            rule(Input(0), Output(1), 0, 6),
            rule(Output(0), Output(1), 4, 4),
        ],
    )?;
    let allow = |side, unit_cost, max_change| Allowance {
        side,
        unit_cost,
        max_change,
    };
    let mut policy = [
        allow(Minimum(0), 1, 3),
        allow(Maximum(1), 4, 2),
        allow(Minimum(2), 5, 3),
        allow(Maximum(3), 1, 3),
    ];
    let ties = std::env::args().any(|a| a == "--ties");
    if ties {
        policy[1].unit_cost = 5;
    }
    let x = [0];
    let answer = plan.weighted_repair(&x, &policy)?;
    if ties {
        let set = answer
            .optima(&plan, &x, &policy)?
            .ok_or("expected feasible repairs")?;
        for (j, a) in policy.iter().enumerate() {
            let range = set.range(Choice::Change(j))?;
            eprintln!(
                "{:?}: relax by {} to {} minutes",
                a.side,
                range.start(),
                range.end()
            );
        }
        let choice = set.question().ok_or("expected a tie")?;
        eprintln!("How many minutes earlier may the first appointment start?");
        for v in set.range(choice)? {
            let branch = set.select(choice, v)?;
            if let WeightedRepair::Optimal {
                witness,
                changes,
                cost,
                ..
            } = branch.example()
            {
                eprintln!("  {v}: schedule {witness:?}, changes {changes:?}, cost {cost}");
            }
            assert_eq!(branch.question(), None);
        }
        print!("{}", set.lean()?);
        return Ok(());
    }
    match &answer {
        WeightedRepair::Blocked(_) => eprintln!("No allowed combination works."),
        WeightedRepair::Optimal {
            changes,
            cost,
            witness,
            ..
        } => {
            eprintln!("Minimum cost: {cost}. One schedule: {witness:?}. No changes applied.");
            for (a, n) in policy.iter().zip(changes) {
                if *n > 0 {
                    eprintln!("  {:?}: relax by {n} at {} per unit", a.side, a.unit_cost);
                }
            }
        }
    }
    print!("{}", answer.lean(&plan, &x, &policy)?);
    Ok(())
}

use super::{Predicate::*, Specification, State, Value, classify, interface};

#[derive(Debug, PartialEq, Eq)]
pub enum Kept {
    A,
    B,
}

#[derive(Debug)]
pub struct Repair {
    pub additions: Vec<String>,
    pub keeps: Kept,
    pub reason: &'static str,
    /// None for a bare header. This describes successful returns only.
    pub inferred_on_return: Option<bool>,
    pub counterexample: Option<String>,
}

/// Extend promises only. Neither the input domain nor the implementation
/// participates in choosing the intended answer.
pub fn repair(source: &str) -> Result<(Specification, Vec<Repair>), String> {
    if crate::quantile::present(source) {
        let report = crate::quantile::refine(source, &[])?;
        let options = report
            .alternatives
            .into_iter()
            .map(|a| {
                let upper = a.program.graph.rank_goal()?.upper;
                Ok(Repair {
                    additions: a.additions,
                    keeps: if upper { Kept::B } else { Kept::A },
                    reason: a.program.reason,
                    inferred_on_return: None,
                    counterexample: None,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        return Ok((report.original, options));
    }
    let mut g = interface(source)?;
    let original = classify(&g)?;
    let Specification::Ambiguous {
        input,
        first,
        second,
    } = &original
    else {
        return Ok((original, vec![]));
    };
    let input = Value::Vector(input.clone());
    let a = Value::Vector(first.clone());
    let b = Value::Vector(second.clone());
    let declared = g.contracts.len();
    let mut repairs: Vec<Repair> = Vec::new();
    let mut state = State::new();
    let body = source.contains('←');
    let analyzed = body && state.assume(&g).is_ok() && state.propagate(&g).is_ok();

    // First try each missing property in isolation, then a membership
    // rule paired with an order. Never invent a length or input restriction.
    let relations = [Permutation, Smallest, Largest];
    let orders = [Asc, Desc];
    let singles = relations.into_iter().chain(orders).map(|p| vec![p]);
    let pairs = relations
        .into_iter()
        .flat_map(|p| orders.map(|q| vec![p, q]));
    for predicates in singles.chain(pairs) {
        g.contracts.truncate(declared);
        if predicates.iter().any(|p| {
            g.contracts
                .iter()
                .any(|c| c.output.is_some() && c.predicate == *p)
        }) {
            continue;
        }
        let additions = predicates
            .iter()
            .map(|p| format!("ensures {} {p}", g.outputs[0].0))
            .collect::<Vec<_>>();
        if repairs
            .iter()
            .any(|r| r.additions.iter().all(|line| additions.contains(line)))
        {
            continue;
        }
        for (i, line) in additions.iter().enumerate() {
            g.add_clause(i + 1, line)?;
        }
        let accepts = |output| {
            g.contracts[declared..]
                .iter()
                .all(|c| c.accepts(&input, output))
        };
        let keeps = match (accepts(&a), accepts(&b)) {
            (true, false) => Kept::A,
            (false, true) => Kept::B,
            _ => continue,
        };
        let Specification::Complete(reason) = classify(&g)? else {
            continue;
        };
        let pending = g
            .contracts
            .iter()
            .filter(|c| c.output.is_some() && analyzed && !state.implies(c))
            .collect::<Vec<_>>();
        let inferred_on_return = body.then_some(analyzed && pending.is_empty());
        // Proposed clauses have no source line. Show the actual execution.
        let counterexample = if pending.is_empty() {
            None
        } else {
            g.admitted_cases().find_map(|(xs, result)| {
                let values = result.ok()?;
                let c = pending.iter().find(|c| !c.holds(&values))?;
                Some(format!(
                    "{xs:?} → {} violates {} {}",
                    values[c.slot],
                    c.output.as_deref()?,
                    c.predicate
                ))
            })
        };
        repairs.push(Repair {
            additions,
            keeps,
            reason,
            inferred_on_return,
            counterexample,
        });
    }
    Ok((original, repairs))
}

//! Conservative, independently checked scratch reuse for array launchers.
//!
//! This verifies launcher slot lifetimes, not SSA storage contracts. The
//! kernel ABI still receives disjoint inputs and output. Aliases and stages
//! with unmodelled storage behavior disable the optimization entirely.
use super::array_wire::{Action, Array, Extent};

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    Unsupported,
    FusionMetadata,
    ScheduleTooLarge,
    InvalidSchedule,
    InvalidReuse,
}

pub struct Plan {
    // Indexed by boundary. A slot is consumed at most once.
    pub candidates: Vec<Option<usize>>,
}

// Candidate search is quadratic. Bound its worst case before allocating or
// scanning so opting in cannot amplify arbitrarily large launcher metadata.
const MAX_BOUNDARIES: usize = 512;

fn uses(program: &Array<'_>) -> Result<Vec<usize>, Refusal> {
    let n = program.boundaries.len();
    if !program.fusions.is_empty() {
        return Err(Refusal::FusionMetadata);
    }
    if n > MAX_BOUNDARIES {
        return Err(Refusal::ScheduleTooLarge);
    }
    if n == 0 || program.result >= n {
        return Err(Refusal::InvalidSchedule);
    }
    let mut last = vec![0; n];
    for (i, boundary) in program.boundaries.iter().enumerate() {
        let mut record = |slot: usize| {
            if slot > i {
                return Err(Refusal::InvalidSchedule);
            }
            last[slot] = i;
            Ok(())
        };
        for guard in &boundary.guards {
            for extent in [&guard.left, &guard.right] {
                if let Extent::Axis(slot, _) = extent {
                    record(*slot)?;
                }
            }
        }
        match (&boundary.stage, i + 1 == n) {
            (None, true) => {}
            (Some(stage), false) => {
                match stage.action {
                    Action::Input
                    | Action::Scalar
                    | Action::Sum
                    | Action::LengthF32
                    | Action::Pointwise
                    | Action::Exp
                    // A fresh destination; never a reuse candidate itself.
                    | Action::Embedding => {}
                    _ => return Err(Refusal::Unsupported),
                }
                for &slot in &stage.operands {
                    record(slot)?;
                }
                if matches!(stage.action, Action::Input) && !stage.operands.is_empty() {
                    return Err(Refusal::InvalidSchedule);
                }
            }
            _ => return Err(Refusal::InvalidSchedule),
        }
    }
    // Every published field escapes after the last boundary, even if it has
    // no users.
    last[program.result] = n;
    for &(_, slot) in &program.fields {
        *last.get_mut(slot).ok_or(Refusal::InvalidSchedule)? = n;
    }
    // Promises observe their slot after the last boundary too.
    for clause in &program.contracts {
        *last.get_mut(clause.slot).ok_or(Refusal::InvalidSchedule)? = n;
    }
    Ok(last)
}

pub fn plan(program: &Array<'_>) -> Result<Plan, Refusal> {
    let last = uses(program)?;
    let mut available = vec![false; last.len()];
    let mut candidates = vec![None; last.len()];
    for (i, boundary) in program.boundaries.iter().enumerate() {
        let Some(stage) = &boundary.stage else { break };
        if matches!(stage.action, Action::Pointwise) {
            if let Some(slot) = (1..=i).find(|&slot| available[slot] && last[slot] < i) {
                candidates[i] = Some(slot);
                available[slot] = false;
            }
            available[i + 1] = true;
        }
    }
    let result = Plan { candidates };
    verify(program, &result)?;
    Ok(result)
}

/// Recompute all facts rather than trusting the proposed assignments.
pub fn verify(program: &Array<'_>, plan: &Plan) -> Result<(), Refusal> {
    let last = uses(program)?;
    if plan.candidates.len() != last.len() {
        return Err(Refusal::InvalidReuse);
    }
    let mut available = vec![false; last.len()];
    for (i, boundary) in program.boundaries.iter().enumerate() {
        if let Some(slot) = plan.candidates[i] {
            if !matches!(
                boundary.stage.as_ref().map(|s| s.action),
                Some(Action::Pointwise)
            ) || slot == 0
                || slot > i
                || !available[slot]
                || last[slot] >= i
            {
                return Err(Refusal::InvalidReuse);
            }
            available[slot] = false;
        }
        if let Some(stage) = &boundary.stage
            && matches!(stage.action, Action::Pointwise)
        {
            available[i + 1] = true;
        }
    }
    Ok(())
}

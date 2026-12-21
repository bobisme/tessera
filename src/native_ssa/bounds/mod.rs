//! Opt-in checked-integer elimination for verified SSA. Guards in the SSA
//! are evidence; annotations, named refinements and caller claims are not.

mod analysis;
pub(crate) mod guard;
mod interval;
mod prefix;
#[cfg(test)]
mod tests;

use self::interval::Interval;
use super::*;

#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub(crate) state_cells: usize,
    pub(crate) work: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            state_cells: 65_536,
            work: 1_000_000,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Proof {
    Operands {
        lhs: Interval,
        rhs: Interval,
        result: Interval,
    },
    Prefix {
        initial: Interval,
        term: Interval,
        iterations: i64,
        all_prefixes: Interval,
    },
}

#[derive(Default, Debug)]
pub(crate) struct Report {
    pub(crate) removed: Vec<(Location, Proof)>,
    pub(crate) retained: usize,
    pub(crate) budget_limited_functions: usize,
}

pub(crate) struct Candidate<'a> {
    original: Verified<'a>,
    rewritten: Option<Module>,
    pub(crate) report: Report,
}

impl Candidate<'_> {
    pub(crate) fn verified(&self) -> Result<Verified<'_>, Error> {
        match &self.rewritten {
            Some(module) => module.verify(),
            None => Ok(self.original),
        }
    }
}

/// Keep all original CFG edges, effects and failure records. A check that
/// cannot fail becomes wrapping arithmetic and a constant false flag, with
/// the same result IDs. There is no new unchecked arithmetic contract.
pub(crate) fn eliminate(source: Verified<'_>, limits: Limits) -> Candidate<'_> {
    eliminate_selected(source, limits, None)
}

/// Specialize only a selected entry, leaving the original fallback unchanged.
pub(crate) fn eliminate_entry(
    source: Verified<'_>,
    entry: FunctionId,
    limits: Limits,
) -> Candidate<'_> {
    eliminate_selected(source, limits, Some(entry))
}

fn eliminate_selected(
    source: Verified<'_>,
    limits: Limits,
    entry: Option<FunctionId>,
) -> Candidate<'_> {
    let mut report = Report::default();
    let mut work = limits.work;
    for (index, function) in source.functions.iter().enumerate() {
        let Some(body) = &function.body else { continue };
        let checked = body
            .blocks
            .iter()
            .flat_map(|block| &block.instructions)
            .filter(|instruction| matches!(instruction.op, Op::Checked(..)))
            .count();
        if checked == 0 || entry.is_some_and(|entry| entry.0 != index) {
            report.retained += checked;
            continue;
        }
        let before = report.removed.len();
        if let Some(proofs) =
            analysis::prove(body, FunctionId(index), limits.state_cells, &mut work)
        {
            report.removed.extend(proofs);
        } else {
            report.budget_limited_functions += 1;
        }
        report.retained += checked - (report.removed.len() - before);
    }
    let rewritten = if report.removed.is_empty() {
        None
    } else {
        let mut module = (*source).clone();
        // Original instruction offsets remain valid when editing backwards.
        for (location, proof) in report.removed.iter().rev() {
            let block = location.block.expect("proof block");
            let index = location.instruction.expect("proof instruction");
            let body = module.functions[block.0.0]
                .body
                .as_mut()
                .expect("proof body");
            let instructions = &mut body.blocks[block.1].instructions;
            let instruction = &mut instructions[index];
            let Op::Checked(math, lhs, rhs) = instruction.op else {
                unreachable!("proof is for a checked operation");
            };
            instruction.op = match math {
                Math::Add => Op::WrapAdd(lhs, rhs),
                Math::Sub => Op::WrapSub(lhs, rhs),
                Math::Mul => Op::WrapMul(lhs, rhs),
                Math::Div => unreachable!("division is retained"),
            };
            let flag = instruction.results.pop().expect("verified failure flag");
            instruction.metadata.reason = Some(format!("integer overflow excluded: {proof}"));
            let metadata = instruction.metadata.clone();
            instructions.insert(
                index + 1,
                Instruction {
                    op: Op::Const(Constant::Bool(false)),
                    results: vec![flag],
                    metadata,
                },
            );
        }
        Some(module)
    };
    Candidate {
        original: source,
        rewritten,
        report,
    }
}

impl std::fmt::Display for Proof {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Operands { lhs, rhs, result } => write!(f, "{lhs}, {rhs} → {result}"),
            Self::Prefix {
                initial,
                term,
                iterations,
                all_prefixes,
            } => {
                write!(
                    f,
                    "seed {initial}, term {term}, at most {iterations} terms → {all_prefixes}"
                )
            }
        }
    }
}

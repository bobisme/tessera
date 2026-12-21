//! Select straight-line, single-consumer regions of the typed ordered plan.
use super::*;
use kernel::fusion::{Expr, Operand};

// On failure the kernel re-evaluates prefixes, so bound generated code size.
const MAX_STAGES: usize = 8;

pub(in crate::composite) struct Region {
    pub start: usize,
    pub end: usize,
    pub function: ssa::FunctionId,
}

impl NativeArray<'_> {
    pub(in crate::composite) fn compile_fusions(
        &mut self,
    ) -> Result<Vec<Region>, ExecutionFailure> {
        // Slots are 0 (initial input), then one per stage. Account for all
        // observations, including guards, aliases and the published result.
        let mut last_use = vec![None; self.steps.len() + 1];
        let ranked = match self.source {
            Source::Ranked(plan) => Some(plan),
            Source::Vector(..) => None,
        };
        for (index, action) in self.steps.iter().enumerate() {
            if let Some(slot) = ranked.and_then(|p| p.steps[index].shared_forward) {
                last_use[slot] = Some(index);
            } else if let StepAction::Run(stage) = action {
                for &slot in &stage.operands {
                    last_use[slot] = Some(index);
                }
            }
        }
        last_use[self.result] = Some(self.steps.len());
        if let Some(plan) = ranked {
            for (&index, guards) in &plan.guards {
                for guard in guards {
                    for extent in guard.extents() {
                        if let calls::Extent::Axis(slot, _) = extent {
                            last_use[slot] = last_use[slot].max(Some(index));
                        }
                    }
                }
            }
        }
        let candidate = |index: usize| {
            if ranked.is_some_and(|p| {
                p.guards.contains_key(&index) || p.steps[index].shared_forward.is_some()
            }) {
                return None;
            }
            match self.steps.get(index)? {
                StepAction::Run(stage) => Some(stage),
                StepAction::Input(_) => None,
            }
        };

        let mut regions = Vec::new();
        let mut start = 0;
        while start < self.steps.len() {
            let Some(Kernel::Binary { rank, .. }) = candidate(start).map(|s| s.kernel) else {
                start += 1;
                continue;
            };
            if rank == 0 {
                start += 1;
                continue;
            }
            let mut end = start + 1;
            let mut reduce = false;
            // A region ends before any guard, admission, alias, shape-changing
            // stage, or use that would require keeping an intermediate alive.
            while end < self.steps.len() && end - start < MAX_STAGES && last_use[end] == Some(end) {
                let Some(stage) = candidate(end) else { break };
                if !stage.operands.contains(&end) {
                    break;
                }
                match stage.kernel {
                    Kernel::Binary { rank: next, .. } if next == rank => end += 1,
                    Kernel::Sum => {
                        reduce = true;
                        end += 1;
                        break;
                    }
                    _ => break,
                }
            }
            if end - start < 2 {
                start += 1;
                continue;
            }
            let mut operands = Vec::new();
            let mut dense_inputs = Vec::new();
            let mut expressions = Vec::new();
            for index in start..end - usize::from(reduce) {
                let stage = candidate(index).expect("selected pointwise stage");
                let Kernel::Binary { math, dense, .. } = stage.kernel else {
                    unreachable!("selected pointwise stage")
                };
                let args = std::array::from_fn(|side| {
                    let slot = stage.operands[side];
                    if slot > start {
                        Operand::Local(slot - start - 1)
                    } else {
                        let input =
                            operands
                                .iter()
                                .position(|&old| old == slot)
                                .unwrap_or_else(|| {
                                    let input = operands.len();
                                    operands.push(slot);
                                    dense_inputs.push(dense[side]);
                                    input
                                });
                        Operand::Input(input)
                    }
                });
                let site = stage.sites.arithmetic.expect("checked binary stage");
                expressions.push(Expr { math, args, site });
            }
            let sum = reduce.then(|| candidate(end - 1).unwrap().sites.arithmetic.unwrap());
            let function = kernel::fusion::compile(
                &mut self.module,
                start,
                self.element,
                &dense_inputs,
                &expressions,
                sum,
            )
            .map_err(invalid_ssa)?;
            regions.push(Region {
                start,
                end,
                function,
            });
            start = end;
        }
        Ok(regions)
    }
}

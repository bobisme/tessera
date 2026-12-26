//! Select straight-line, single-consumer regions of the typed ordered plan.
use super::*;
use crate::native_ssa::launcher::explain::FusionBarrier;
use kernel::fusion::{Expr, Operand};

// On failure the kernel re-evaluates prefixes, so bound generated code size.
const MAX_STAGES: usize = 8;

pub(in crate::composite) struct Region {
    pub start: usize,
    pub end: usize,
    pub function: ssa::FunctionId,
}

impl NativeArray<'_> {
    /// `record` receives decisions at the checks that stop each attempt.
    pub(in crate::composite) fn compile_fusions(
        &mut self,
        mut record: impl FnMut(FusionBarrier),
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
            } else if let StepAction::Layout(stage) = action {
                // A tape observes its retained values and every shape it
                // names, so neither may stay inside a fused region.
                for slot in stage.operands.iter().copied().chain(stage.layout.slots()) {
                    last_use[slot] = Some(index);
                }
            } else if let StepAction::Flatten(slot) = action {
                last_use[*slot] = Some(index);
            } else if let StepAction::Reshape { source, axes } = action {
                last_use[*source] = Some(index);
                for slot in axes.iter().flat_map(map::axis_slots) {
                    last_use[slot] = Some(index);
                }
            } else if let StepAction::Slice { source, .. } | StepAction::Take { source, .. } =
                action
            {
                last_use[*source] = Some(index);
            }
        }
        for (index, action) in self.steps.iter().enumerate() {
            match action {
                // Zero items and a lifted body observe these slots at any
                // point up to the end of the map.
                StepAction::Each(each) => {
                    let extents = each.empty.iter().flatten().filter_map(|axis| match axis {
                        map::EmptyAxis::Extent(calls::Extent::Axis(slot, _)) => Some(slot),
                        _ => None,
                    });
                    let lifted = each.lifted.iter().flat_map(|lifted| &lifted.uses);
                    for &slot in extents.chain(lifted).chain([&each.source]) {
                        last_use[slot] = last_use[slot].max(Some(each.end));
                    }
                }
                StepAction::Stack { result, .. } => {
                    last_use[*result] = last_use[*result].max(Some(index));
                }
                _ => {}
            }
        }
        for &(_, slot) in &self.fields {
            last_use[slot] = Some(self.steps.len());
        }
        // A promise observes its slot at the publication boundary.
        for clause in &self.contracts {
            last_use[clause.slot] = Some(self.steps.len());
        }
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
            if let Some(plan) = ranked {
                if plan.guards.contains_key(&index) {
                    return Err("shape-guard");
                }
                if plan.steps[index].shared_forward.is_some() {
                    return Err("alias");
                }
            }
            match &self.steps[index] {
                StepAction::Run(stage) => Ok(stage),
                StepAction::Input(_) => Err("input-admission"),
                StepAction::Flatten(_) => Err("flatten-view"),
                StepAction::Reshape { .. } => Err("reshape-view"),
                StepAction::Slice { .. } => Err("slice-view"),
                StepAction::Take { .. } => Err("take-view"),
                StepAction::Layout(_)
                    if matches!(ranked.map(|p| &p.steps[index].op), Some(Grad(_))) =>
                {
                    Err("reverse-pass")
                }
                StepAction::Layout(_) => Err("whole-buffer-kernel"),
                StepAction::Result { .. } => Err("reverse-pass"),
                StepAction::Each(_) | StepAction::Stack { .. } => Err("map-boundary"),
            }
        };
        let mut barrier = |start, before, reason| {
            record(FusionBarrier {
                start,
                before,
                reason,
            })
        };

        let mut regions = Vec::new();
        let mut fused = Vec::new();
        let mut start = 0;
        while start < self.steps.len() {
            let rank = match candidate(start).map(|s| s.kernel) {
                Ok(Kernel::Binary { rank, .. }) if rank != 0 => Ok(rank),
                Ok(kernel) => Err(kernel_barrier(kernel)),
                Err(reason) => Err(reason),
            };
            let rank = match rank {
                Ok(rank) => rank,
                Err(reason) => {
                    barrier(start, start, reason);
                    start += 1;
                    continue;
                }
            };
            let mut end = start + 1;
            let mut reduce = false;
            // A region ends before any guard, admission, alias, shape-changing
            // stage, or use that would require keeping an intermediate alive.
            while end < self.steps.len() {
                if end - start >= MAX_STAGES {
                    barrier(start, end, "region-stage-limit");
                    break;
                }
                if last_use[end] != Some(end) {
                    barrier(start, end, "intermediate-not-last-used-by-next-stage");
                    break;
                }
                let stage = match candidate(end) {
                    Ok(stage) => stage,
                    Err(reason) => {
                        barrier(start, end, reason);
                        break;
                    }
                };
                if !stage.operands.contains(&end) {
                    barrier(start, end, "next-stage-does-not-consume-intermediate");
                    break;
                }
                match stage.kernel {
                    Kernel::Binary { rank: next, .. } if next == rank => end += 1,
                    Kernel::Sum => {
                        reduce = true;
                        end += 1;
                        break;
                    }
                    kernel => {
                        barrier(start, end, kernel_barrier(kernel));
                        break;
                    }
                }
            }
            if end - start < 2 {
                if end == self.steps.len() {
                    barrier(start, end, "end-of-schedule");
                }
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
                let stage = (self.site(index).0, self.origin(index));
                expressions.push(Expr { math, args, stage });
            }
            let sum = reduce.then(|| (self.site(end - 1).0, self.origin(end - 1)));
            let (function, sites) = kernel::fusion::compile(
                &mut self.module,
                start,
                self.element,
                &dense_inputs,
                expressions,
                sum,
            )
            .map_err(invalid_ssa)?;
            fused.extend((start..end).zip(sites));
            regions.push(Region {
                start,
                end,
                function,
            });
            start = end;
        }
        for (index, site) in fused {
            let StepAction::Run(stage) = &mut self.steps[index] else {
                unreachable!("selected pointwise stage")
            };
            stage.fused = Some(site);
        }
        Ok(regions)
    }
}

fn kernel_barrier(kernel: Kernel) -> &'static str {
    match kernel {
        Kernel::Binary { rank: 0, .. } | Kernel::Literal(_) => "scalar-stage",
        Kernel::Binary { .. } => "rank-change",
        Kernel::Sum => "reduction-cannot-start-region",
        Kernel::SumAxis { .. } => "axis-reduction",
        Kernel::Length => "length",
        Kernel::Positive => "filter",
        Kernel::Matmul => "matmul",
        Kernel::Embedding => "embedding",
        Kernel::SwapAxes { .. } => "layout-change",
        Kernel::Exp { .. } => "unary-exp",
        Kernel::Abs { .. } => "unary-abs",
        Kernel::Sign => "unary-sign",
        Kernel::Sqrt { .. } => "unary-sqrt",
    }
}

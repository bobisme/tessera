//! Which arms of its branches a program reaches over many runs.
use super::{EvaluationMode, Input, Layout, Plan, Scalar, ScalarOp};
use crate::{ExecutionFailure, ExecutionLimits, SourceSpan, observe::coverage::ScalarEvent};
use std::ops::Range;

/// The arms of every `if` and `match` of a plan.
pub(crate) struct Arms {
    /// The first arm of every step.
    first: Vec<usize>,
    reached: Vec<bool>,
}

/// An arm of a branch and whether a run reached it.
pub(crate) struct Arm {
    /// Where the branch is.
    pub branch: SourceSpan,
    /// Where the arm starts: its first step, and the call that this is part of.
    pub starts: Vec<SourceSpan>,
    pub steps: Range<usize>,
    pub reached: bool,
}

impl Plan {
    pub(crate) fn arms(&self) -> Arms {
        let mut total = 0;
        let mut first = Vec::with_capacity(self.steps.len());
        for step in &self.steps {
            first.push(total);
            total += match &step.op {
                ScalarOp::Match(branch) => branch.arms.len(),
                ScalarOp::Select { lazy: true, .. } => 2,
                _ => 0,
            };
        }
        Arms {
            first,
            reached: vec![false; total],
        }
    }

    /// Run in source order and add the arms that this input reaches.
    pub(crate) fn run_reaching(
        &self,
        inputs: &[Scalar],
        limits: ExecutionLimits,
        arms: &mut Arms,
    ) -> Result<Scalar, ExecutionFailure> {
        let Layout::Leaf(id) = self.result_layout else {
            return Err("a function must return a single value".into());
        };
        self.run_evaluation::<true, _>(
            Input::Machine(inputs),
            false,
            None,
            EvaluationMode {
                reference: true,
                limits,
            },
            |event| match event {
                ScalarEvent::Arm { step, selected, .. }
                    if matches!(self.steps[step].op, ScalarOp::Select { .. }) =>
                {
                    arms.reached[arms.first[step] + selected] = true;
                }
                ScalarEvent::MatchSelected(step, arm) => {
                    arms.reached[arms.first[step] + arm] = true;
                }
                _ => {}
            },
            |run| Ok(run.values[id].clone()),
        )
    }

    /// Every arm that the source shows. A function that is called twice is here
    /// twice. An arm without steps of its own, such as `else state`, is not.
    pub(crate) fn reached(&self, arms: &Arms) -> Vec<Arm> {
        let generated = self.generated_steps();
        let mut found = vec![];
        for (i, step) in self.steps.iter().enumerate() {
            let Some(origin) = &step.origin else { continue };
            let mut add = |at: usize, starts: Vec<SourceSpan>, steps: &Range<usize>| {
                if !starts.is_empty() {
                    found.push(Arm {
                        branch: origin.clone(),
                        starts,
                        steps: steps.clone(),
                        reached: arms.reached[arms.first[i] + at],
                    });
                }
            };
            match &step.op {
                _ if generated[i] => {}
                ScalarOp::Match(branch) if !branch.generated => {
                    let bodies = branch.blocks.as_chunks::<2>().0;
                    for (at, (arm, [_, body])) in branch.arms.iter().zip(bodies).enumerate() {
                        add(at, vec![arm.site.clone()], &body.steps);
                    }
                }
                ScalarOp::Select { arms, lazy: true } => {
                    for (at, arm) in arms.iter().enumerate() {
                        let first = self.steps[arm.steps.clone()].first();
                        let places = first.map(|step| [&step.origin, &step.call]);
                        let places = places.into_iter().flatten().flatten();
                        add(at, places.cloned().collect(), &arm.steps);
                    }
                }
                _ => {}
            }
        }
        found
    }
}

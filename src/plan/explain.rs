//! Static decisions for the optimized integer interpreter. No input is run.
use super::{Graph, MAX_PREFIX, Op, lean};
use serde::Serialize;
use std::fmt;

#[derive(Serialize)]
pub struct Explanation {
    scope: &'static str,
    promises: Vec<String>,
    additional_assumptions: Vec<String>,
    steps: Vec<Step>,
    outputs: Vec<(String, usize)>,
}

#[derive(Serialize)]
struct Step {
    slot: usize,
    expression: String,
    inputs: Vec<usize>,
    uses: usize,
    selected: String,
    guards: Vec<String>,
    model_law: Option<&'static str>,
    modeled_work: &'static str,
    eliminated_buffer: Option<&'static str>,
    rejected: Vec<Rejection>,
}

#[derive(Serialize)]
struct Rejection {
    alternative: &'static str,
    reason: String,
    counterexample: Option<&'static str>,
}

impl Step {
    fn reject(
        &mut self,
        alternative: &'static str,
        reason: impl Into<String>,
        counterexample: Option<&'static str>,
    ) {
        self.rejected.push(Rejection {
            alternative,
            reason: reason.into(),
            counterexample,
        });
    }
}

impl Graph {
    pub fn explain_plan(&self) -> Explanation {
        let uses = self.use_counts();
        let mut choices = vec![None; self.nodes.len() + 1];
        for site in self.obligations() {
            choices[site.producer] = Some((site.take, site.claim));
        }
        let mut steps = Vec::with_capacity(self.nodes.len());
        for (i, node) in self.nodes.iter().enumerate() {
            let slot = i + 1;
            let mut step = Step {
                slot,
                expression: node.pipeline(),
                inputs: vec![node.source],
                uses: uses[slot],
                selected: node.op.operation().into(),
                guards: vec![],
                model_law: None,
                modeled_work: "reference operation",
                eliminated_buffer: None,
                rejected: vec![],
            };
            match &node.op {
                Op::Binary(_, rhs) => step.inputs.push(*rhs),
                Op::Frequencies => {
                    step.modeled_work =
                        "one input scan; build one first-seen count table for all uses"
                }
                Op::KeysByCount { .. } => {
                    step.modeled_work = "stable sort of all count rows and key extraction";
                    step.reject("reverse the opposite ranking","equal counts must keep first-seen order",
                        Some("For take 3 then product on [2,3,5,7], stable [2,3,5] gives 30; reversed [7,5,3] gives 105."));
                }
                Op::Sort => step.modeled_work = "copy and sort the full input",
                Op::Reverse | Op::Positive => {
                    step.modeled_work = "one full scan; materialize the result"
                }
                Op::Take(k) => {
                    step.modeled_work = "check length and copy k elements on success";
                    step.guards
                        .push(format!("strict take: fail if fewer than {k} elements"));
                    if node.source != 0 && choices[node.source].is_none() {
                        let producer = &self.nodes[node.source - 1].op;
                        let ranked = matches!(producer, Op::KeysByCount { .. } | Op::Sort);
                        if ranked || matches!(producer, Op::Positive | Op::Reverse) {
                            if uses[node.source] != 1 {
                                step.reject("truncate producer",format!("%{} has {} uses including outputs; preserve its full value",node.source,uses[node.source]),None);
                            } else if ranked && *k > MAX_PREFIX {
                                step.reject("bounded insertion",format!("k={k} exceeds the planner cutoff {MAX_PREFIX}; insertion can move k entries per row"),None);
                            }
                        }
                    }
                }
                Op::Product | Op::Sum => {
                    step.modeled_work = "one ordered checked fold, stopping at first overflow";
                    step.reject(
                        "reassociate fold",
                        "checked i64 arithmetic must preserve intermediate failures",
                        Some(if matches!(node.op, Op::Sum) {
                            "[MAX,1,-1]: (MAX+1)+(-1) overflows; MAX+(1+(-1)) succeeds."
                        } else {
                            "[MAX,2,0]: (MAX×2)×0 overflows; MAX×(2×0) succeeds."
                        }),
                    );
                }
                Op::SelectRank(_) => {
                    step.selected = "partition at selected rank".into();
                    step.model_law = Some("Graph.Quantile.certified");
                    step.modeled_work = "partition a copy of the input";
                    step.reject("full sort", "only one rank is required", None);
                }
                Op::Indexed(p) if p.is_distance() => {
                    step.selected = "centered pair distance".into();
                    step.model_law = Some("Graph.Report.Distance.checked");
                    step.modeled_work = "linear scan instead of quadratic pair enumeration";
                    step.guards.push("checked row bound".into());
                    step.reject("enumerate ordered pairs", "quadratic work", None);
                }
                _ => {}
            }
            if let Some((take, claim)) = choices[slot] {
                step.selected = claim.to_string();
                step.guards
                    .push(format!("single use by strict take %{take}"));
                step.model_law = Some(lean::theorem(claim));
                step.eliminated_buffer = Some("full producer result; retain at most k elements");
                step.modeled_work = match node.op {
                    Op::Reverse => "read at most k elements from the end",
                    Op::Positive => "scan until k positive elements or end of input",
                    _ => {
                        step.guards.push(format!("planner cutoff k ≤ {MAX_PREFIX}"));
                        "one backward scan for k > 0; insert before ties, moving at most k entries per row"
                    }
                };
                step.reject(
                    "materialize full producer",
                    "only the strict prefix is consumed",
                    None,
                );
            }
            steps.push(step);
        }
        Explanation {
            scope: "Optimized integer plan. Work is modeled; law names refer to models. No execution or proof check performed.",
            promises: self
                .contracts
                .iter()
                .map(|c| c.text.clone())
                .chain(
                    self.helper_contracts
                        .iter()
                        .map(|(name, c)| format!("{name}: {}", c.text)),
                )
                .collect(),
            additional_assumptions: vec![],
            steps,
            outputs: self.outputs.clone(),
        }
    }
}

impl fmt::Display for Explanation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{}", self.scope)?;
        for promise in &self.promises {
            writeln!(f, "Promise: {promise}")?;
        }
        writeln!(f, "Additional assumptions: none")?;
        for s in &self.steps {
            writeln!(
                f,
                "%{} = {} ({} use{}): {}",
                s.slot,
                s.expression,
                s.uses,
                if s.uses == 1 { "" } else { "s" },
                s.selected
            )?;
            writeln!(f, "  Work: {}", s.modeled_work)?;
            if let Some(buffer) = s.eliminated_buffer {
                writeln!(f, "  Removed: {buffer}")?;
            }
            for guard in &s.guards {
                writeln!(f, "  Guard: {guard}")?;
            }
            if let Some(law) = s.model_law {
                writeln!(f, "  Model law: {law}")?;
            }
            for r in &s.rejected {
                writeln!(f, "  Rejected {}: {}", r.alternative, r.reason)?;
                if let Some(witness) = r.counterexample {
                    writeln!(f, "    {witness}")?;
                }
            }
        }
        for (name, slot) in &self.outputs {
            writeln!(f, "Output {name}: %{slot}")?;
        }
        Ok(())
    }
}

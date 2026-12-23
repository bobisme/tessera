use super::{Graph, Op, State, Ty};
use crate::parser::Call;
use std::collections::BTreeMap;

// Components lower to a single, eager chain. Reject extra nodes, including
// unused bindings: they might fail even if the returned value looks safe.
impl Graph {
    pub(crate) fn pipeline_ops(
        &self,
        input: usize,
        output: usize,
        start: usize,
        end: usize,
    ) -> Result<Vec<Op>, String> {
        let mut slot = input;
        let mut ops = Vec::new();
        for (i, node) in self.nodes.iter().enumerate().take(end).skip(start) {
            if node.source != slot
                || !matches!(
                    node.op,
                    Op::Sort
                        | Op::Reverse
                        | Op::Take(_)
                        | Op::Positive
                        | Op::Frequencies
                        | Op::KeysByCount { .. }
                )
            {
                return Err("expected a linear vector or frequency helper".into());
            }
            ops.push(node.op.clone());
            slot = i + 1;
        }
        if slot != output || self.ty(input) != Ty::Vector {
            return Err("expected an Int[] → Int[] helper pipeline".into());
        }
        Ok(ops)
    }

    pub(crate) fn check_helpers(
        &mut self,
        scopes: BTreeMap<&str, Vec<(usize, String)>>,
        mut sites: Vec<Call<'_>>,
    ) -> Result<(), String> {
        let slots = |site: &Call<'_>| {
            site.layouts
                .as_ref()
                .and_then(|(input, output)| input.leaf().copied().zip(output.leaf().copied()))
                .ok_or_else(|| format!("helper {}: contracts require a vector pipeline", site.name))
        };
        let mut validated = BTreeMap::new();
        for (name, lines) in scopes {
            let site = sites
                .iter()
                .find(|s| s.name == name)
                .ok_or_else(|| format!("no call to contracted helper {name}"))?;
            let (input, output) = slots(site)?;
            let ops = self
                .pipeline_ops(input, output, site.start, site.end)
                .map_err(|e| format!("helper {name}: {e}"))?;
            let mut helper = Graph::default();
            let mut slot = 0;
            for (i, op) in ops.iter().enumerate() {
                slot = helper.push(slot, op.clone(), self.nodes[site.start + i].line)?;
            }
            helper.outputs.push(("result".into(), slot));
            for (line, text) in lines {
                helper.add_clause(line, &text)?;
            }
            helper
                .validate_component()
                .map_err(|e| format!("helper {name}: {e}"))?;
            validated.insert(name, (ops, helper));
        }
        // Check obligations at the call boundary. A later successful take
        // cannot be used to justify an earlier call's input requirement.
        let mut state = State::new();
        state.assume(self)?;
        let mut cursor = 0;
        sites.sort_by_key(|s| s.start);
        for site in sites {
            let Some((ops, helper)) = validated.get(site.name) else {
                continue;
            };
            let (input, output) = slots(&site)?;
            if self.pipeline_ops(input, output, site.start, site.end)? != *ops {
                return Err(format!("inconsistent expansion of helper {}", site.name));
            }
            while cursor < site.start {
                state.step(self, cursor)?;
                cursor += 1;
            }
            if let Some(req) = helper
                .contracts
                .iter()
                .find(|c| c.output.is_none() && !state.establishes(input, c.predicate))
            {
                return Err(format!(
                    "helper {}: cannot establish {} for %{}",
                    site.name, req.text, input
                ));
            }
        }
        for (name, (_, helper)) in validated {
            if let Some(site) = helper.selection_site(name) {
                self.helper_selections.push(site);
            }
            self.helper_contracts
                .extend(helper.contracts.into_iter().map(|c| (name.to_owned(), c)));
        }
        Ok(())
    }

    pub(crate) fn validate_component(&self) -> Result<(), String> {
        self.validate_promises(true)
    }

    // Corpus programs can have checked failures after a reusable prefix
    // (e.g. an overflowing product). Each extracted helper must still be total.
    pub(crate) fn validate_promises(&self, require_total: bool) -> Result<(), String> {
        let mut state = State::new();
        state.assume(self)?;
        state.propagate(self)?;
        if require_total && let Some(guard) = state.guards.first() {
            return Err(format!("unresolved condition: {guard}"));
        }
        if let Some(c) = self
            .contracts
            .iter()
            .find(|c| c.output.is_some() && !state.implies(c))
        {
            return Err(format!("cannot establish {}", c.text));
        }
        Ok(())
    }
}

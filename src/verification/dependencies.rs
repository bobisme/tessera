use super::{Claim, Graph};
use crate::{Op, parser::ModuleCall};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// One application of a reusable Lean theorem to the current linked graph.
/// Multiple identical applications need only one receipt.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Application {
    pub claim: Claim,
    pub dependencies: String,
    pub entry_assumptions: Vec<String>,
}

pub(crate) fn proof_digest(data: &Value) -> String {
    blake3::Hasher::new_derive_key("tessera proof dependencies v1")
        .update(data.to_string().as_bytes())
        .finalize()
        .to_hex()
        .to_string()
}

impl Graph {
    pub(crate) fn proof_applications(
        &self,
        context: &str,
        calls: &[ModuleCall],
        declarations: &BTreeMap<&str, String>,
    ) -> Vec<Application> {
        let prefixes = self.obligations();
        let contracts = self.entry_contract_sites();
        if prefixes.is_empty() && contracts.is_empty() && self.helper_selections.is_empty() {
            return vec![];
        }

        let mut containing = vec![BTreeSet::new(); self.nodes.len()];
        let mut aliases = vec![vec![]; self.nodes.len() + 1];
        for call in calls {
            let digest = declarations[call.name.as_str()].as_str();
            for scopes in &mut containing[call.start..call.end] {
                scopes.insert(digest);
            }
            let _: Result<_, std::convert::Infallible> = call.output.try_map(&mut |&slot| {
                if slot <= call.start {
                    // A forwarding call need not emit a node. Without a
                    // distinct output slot, apply its dependencies to later
                    // consumers of the forwarded slot.
                    aliases[slot].push((call.end, digest));
                }
                Ok(())
            });
        }
        let mut nodes = vec![proof_digest(&json!("input"))];
        let operand = |nodes: &[String], slot: usize, consumer: usize| {
            let forwarding: BTreeSet<_> = aliases[slot]
                .iter()
                .filter(|&&(end, _)| end <= consumer)
                .map(|&(_, digest)| digest)
                .collect();
            json!([nodes[slot], forwarding])
        };
        for (i, node) in self.nodes.iter().enumerate() {
            let src = operand(&nodes, node.source, i);
            let op = match node.op {
                Op::Binary(op, rhs) => json!([format!("{op:?}"), operand(&nodes, rhs, i)]),
                // Debug values in this build-local identifier carry the
                // operator parameters; slots use their dependency digest.
                ref op => json!(format!("{op:?}")),
            };
            nodes.push(proof_digest(&json!([
                op,
                src,
                format!("{:?}", node.ty),
                containing[i],
            ])));
        }

        let assumptions: Vec<_> = self
            .contracts
            .iter()
            .filter(|clause| clause.output.is_none())
            .map(|clause| format!("{:?}", clause.predicate))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let application = |claim, scope: Value| Application {
            claim,
            dependencies: proof_digest(&json!([context, scope])),
            entry_assumptions: assumptions.clone(),
        };

        let mut applications = prefixes
            .into_iter()
            .map(|site| application(site.claim, json!(["prefix", nodes[site.take]])))
            .collect::<BTreeSet<_>>();
        for (site, slots) in contracts {
            let outputs = slots
                .iter()
                .map(|&slot| operand(&nodes, slot, self.nodes.len()))
                .collect::<Vec<_>>();
            let promises = self
                .contracts
                .iter()
                .filter(|clause| clause.output.is_some() && slots.contains(&clause.slot))
                .map(|clause| (&clause.output, format!("{:?}", clause.predicate)))
                .collect::<BTreeSet<_>>();
            applications.insert(application(
                site.claim,
                json!(["entry_contract", site.quota, outputs, promises]),
            ));
        }
        for site in &self.helper_selections {
            applications.insert(application(
                site.claim,
                json!([
                    "helper_contract",
                    site.quota,
                    declarations[site.name.as_str()]
                ]),
            ));
        }
        applications.into_iter().collect()
    }
}

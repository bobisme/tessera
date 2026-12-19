//! Serialize the original graph and the prefix choices used by Graph::body.
//! Only numeric field bytes, slots, quotas and fixed constructors enter Lean.
use super::{Claim, Graph, Op, VectorOp};
use crate::numeric::Binary;
use std::fmt::Write;
mod selection;

struct Plan {
    fields: String,
    before: String,
    after: String,
    proof: String,
}

fn original(op: &Op, src: usize) -> String {
    match op {
        Op::Indexed(_) | Op::Abs | Op::Sign => {
            unreachable!("composite graphs cannot issue selection certificates")
        }
        Op::Sort => format!(".full .sort {src}"),
        Op::Reverse => format!(".full .rev {src}"),
        Op::Positive => format!(".full .pos {src}"),
        Op::KeysByCount { descending } => format!(".full (.keys {descending}) {src}"),
        Op::Take(k) => format!(".take {src} {k}"),
        // Unary opaque nodes repeat their input on the second edge.
        Op::Frequencies => format!(".op 0 {src} {src}"),
        Op::Product => format!(".op 1 {src} {src}"),
        Op::Sum => format!(".op 2 {src} {src}"),
        Op::Length => format!(".op 3 {src} {src}"),
        Op::Binary(op, rhs) => {
            let tag = match op {
                Binary::Add => 4,
                Binary::Sub => 5,
                Binary::Mul => 6,
                Binary::Div => 7,
            };
            format!(".op {tag} {src} {rhs}")
        }
    }
}

fn optimized(claim: Claim, src: usize) -> String {
    match claim {
        Claim::StablePrefix { candidate, .. } => format!(
            ".limit (.keys {}) {src} {}",
            candidate.descending, candidate.k
        ),
        Claim::VectorPrefix { op, limit, .. } => {
            let p = match op {
                VectorOp::Sort => "sort",
                VectorOp::Reverse => "rev",
                VectorOp::Positive => "pos",
            };
            format!(".limit .{p} {src} {limit}")
        }
        _ => unreachable!("only executable prefix choices"),
    }
}

impl Graph {
    /// A closed Lean proof script for the current graph. Only the worker
    /// supplies imports; exported files include their own import header.
    pub fn certificate(&self) -> String {
        self.proof_plan(false).equivalence()
    }

    /// Spike 23 control for comparing elaboration of the same theorem.
    #[doc(hidden)]
    pub fn tactic_certificate(&self) -> String {
        self.proof_plan(true).equivalence()
    }

    fn proof_plan(&self, tactics: bool) -> Plan {
        let mut choices = vec![None; self.nodes.len()];
        for site in self.obligations() {
            choices[site.producer - 1] = Some(site.claim);
        }
        let fields = self
            .outputs
            .iter()
            .map(|(name, id)| format!("({:?}, {id})", name.as_bytes()))
            .collect::<Vec<_>>()
            .join(", ");
        let mut before = vec![];
        let mut after = vec![];
        let mut proof = if tactics {
            String::from("by\n  apply Graph.equivalent\n")
        } else {
            String::from("Graph.checked ops s rfl\n")
        };
        for (node, choice) in self.nodes.iter().zip(choices) {
            let op = original(&node.op, node.source);
            if tactics {
                let rule = match (&node.op, choice) {
                    (_, Some(_)) => "limit rfl",
                    (Op::Take(_), _) => "take (by decide)",
                    (Op::KeysByCount { .. } | Op::Sort | Op::Reverse | Op::Positive, _) => {
                        "full rfl"
                    }
                    _ => "op rfl rfl",
                };
                writeln!(proof, "  apply Graph.Cert.{rule}").unwrap();
            }
            after.push(choice.map_or_else(|| op.clone(), |c| optimized(c, node.source)));
            before.push(op);
        }
        if tactics {
            proof.push_str("  exact Graph.Cert.done (by decide)\n");
        }
        Plan {
            fields,
            before: before.join(", "),
            after: after.join(", "),
            proof,
        }
    }
}

impl Plan {
    fn equivalence(&self) -> String {
        let Self {
            fields,
            before,
            after,
            proof,
        } = self;
        format!(
            "open StableTop\n\n-- Fields: UTF-8 bytes and slot. Slot zero is the input.\n\
            theorem tesseraProof0 (ops : Graph.Ops) (s : Graph.Store) :\n    \
            Graph.run ops [{fields}] 1 s [{}] =\n    \
            Graph.run ops [{fields}] 1 s [{}] := {proof}",
            before, after
        )
    }
}

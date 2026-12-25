//! Serialize the original graph and the prefix choices used by Graph::body.
//! Only numeric field bytes, slots, quotas and fixed constructors enter Lean.
use super::{Claim, Graph, Op, VectorOp};
use crate::numeric::Binary;
use serde_json::{Value, json};
use std::fmt::{self, Write};
mod pair;
mod selection;

struct Plan {
    fields: String,
    before: String,
    after: String,
    proof: String,
}

// Keep one lowering for the portable text and direct kernel paths.
#[derive(Clone, Copy)]
enum Producer {
    Vector(&'static str),
    Keys(bool),
}

impl Producer {
    fn data(self) -> Value {
        match self {
            Self::Vector(p) => json!(p),
            Self::Keys(desc) => json!(desc),
        }
    }
}

impl fmt::Display for Producer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Vector(p) => write!(f, ".{p}"),
            Self::Keys(d) => write!(f, "(.keys {d})"),
        }
    }
}

#[derive(Clone, Copy)]
enum Instruction {
    Full(Producer, usize),
    Limit(Producer, usize, usize),
    Take(usize, usize),
    Opaque(u8, usize, usize),
}

impl Instruction {
    fn data(self) -> Value {
        match self {
            Self::Full(p, i) => json!(["full", p.data(), i]),
            Self::Limit(p, i, k) => json!(["limit", p.data(), i, k]),
            Self::Take(i, k) => json!(["take", i, k]),
            Self::Opaque(t, i, j) => json!(["op", t, i, j]),
        }
    }
}

impl fmt::Display for Instruction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Full(p, i) => write!(f, ".full {p} {i}"),
            Self::Limit(p, i, k) => write!(f, ".limit {p} {i} {k}"),
            Self::Take(i, k) => write!(f, ".take {i} {k}"),
            Self::Opaque(t, i, j) => write!(f, ".op {t} {i} {j}"),
        }
    }
}

fn original(op: &Op, src: usize) -> Instruction {
    use Instruction::*;
    match op {
        Op::Indexed(p) if p.is_distance() => Opaque(8, src, src),
        Op::Stage(_) | Op::Indexed(_) | Op::Abs | Op::Sign | Op::Test(_) => {
            unreachable!("composite and test graphs cannot issue selection certificates")
        }
        Op::Sort => Full(Producer::Vector("sort"), src),
        Op::Reverse => Full(Producer::Vector("rev"), src),
        Op::Positive => Full(Producer::Vector("pos"), src),
        Op::KeysByCount { descending } => Full(Producer::Keys(*descending), src),
        Op::Take(k) => Take(src, *k),
        // Unary opaque nodes repeat their input on the second edge.
        Op::Frequencies => Opaque(0, src, src),
        Op::Product => Opaque(1, src, src),
        Op::SelectRank(r) => Opaque(r.tag(), src, src),
        Op::Sum => Opaque(2, src, src),
        Op::Length => Opaque(3, src, src),
        Op::ToF64 => Opaque(9, src, src),
        Op::Binary(op, rhs) => {
            let tag = match op {
                Binary::Add => 4,
                Binary::Sub => 5,
                Binary::Mul => 6,
                Binary::Div => 7,
            };
            Opaque(tag, src, *rhs)
        }
    }
}

fn optimized(claim: Claim, src: usize) -> Instruction {
    match claim {
        Claim::StablePrefix { candidate, .. } => {
            Instruction::Limit(Producer::Keys(candidate.descending), src, candidate.k)
        }
        Claim::VectorPrefix { op, limit, .. } => {
            let p = match op {
                VectorOp::Sort => "sort",
                VectorOp::Reverse => "rev",
                VectorOp::Positive => "pos",
            };
            Instruction::Limit(Producer::Vector(p), src, limit)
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

    fn instructions(&self) -> impl Iterator<Item = (Instruction, Instruction)> + '_ {
        let mut choices = vec![None; self.nodes.len()];
        for site in self.obligations() {
            choices[site.producer - 1] = Some(site.claim);
        }
        self.nodes.iter().zip(choices).map(|(node, choice)| {
            let op = original(&node.op, node.source);
            (op, choice.map_or(op, |c| optimized(c, node.source)))
        })
    }

    fn graph_data(&self) -> Vec<Value> {
        let (before, after): (Vec<_>, Vec<_>) = self
            .instructions()
            .map(|(a, b)| (a.data(), b.data()))
            .unzip();
        vec![
            json!(self.outputs),
            Value::Array(before),
            Value::Array(after),
        ]
    }

    /// Closed graph data for Lean's kernel replay protocol.
    pub fn graph_request(&self) -> String {
        Value::Array(self.graph_data()).to_string()
    }

    fn proof_plan(&self, tactics: bool) -> Plan {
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
        for (op, replacement) in self.instructions() {
            if tactics {
                let rule = match replacement {
                    Instruction::Limit(..) => "limit rfl",
                    Instruction::Take(..) => "take (by decide)",
                    Instruction::Full(..) => "full rfl",
                    Instruction::Opaque(..) => "op rfl rfl",
                };
                writeln!(proof, "  apply Graph.Cert.{rule}").unwrap();
            }
            after.push(replacement.to_string());
            before.push(op.to_string());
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

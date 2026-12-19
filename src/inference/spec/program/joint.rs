//! Rank workspace for a whole record. Prefer fewer full ranks, then fewer
//! retained entries. One rank producer belongs to exactly one fan-out, so
//! the cost deltas of the supported groups add independently.
use super::{Graph, Op, Safety, SearchStats};
use crate::verification::{Claim, VectorOp};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RankCost {
    pub full: usize,
    pub bounded_entries: usize,
}

impl Graph {
    pub fn rank_cost(&self) -> RankCost {
        let mut cost = RankCost {
            full: self
                .nodes
                .iter()
                .filter(|n| matches!(n.op, Op::Sort | Op::KeysByCount { .. }))
                .count(),
            bounded_entries: 0,
        };
        // Use the executable plan, including its threshold and single-use test.
        for site in self.obligations() {
            let limit = match site.claim {
                Claim::StablePrefix { candidate, .. } => candidate.k,
                Claim::VectorPrefix {
                    op: VectorOp::Sort,
                    limit,
                    ..
                } => limit,
                _ => continue,
            };
            cost.full -= 1;
            cost.bounded_entries += limit;
        }
        cost
    }

    // Rebuild in topological order. Emit the largest existing take first,
    // even when the shortest field was requested first.
    pub(crate) fn project(
        &self,
        producer: usize,
        cap: usize,
        header: &str,
    ) -> Result<Self, String> {
        let mut out = Self::default();
        let mut slots = vec![0];
        let mut shared = 0;
        for (i, node) in self.nodes.iter().enumerate() {
            let id = if node.source == producer {
                if node.op == Op::Take(cap) {
                    shared
                } else {
                    out.push(shared, node.op.clone(), 1)?
                }
            } else {
                let mut op = node.op.clone();
                if let Op::Binary(_, rhs) = &mut op {
                    *rhs = slots[*rhs];
                }
                out.push(slots[node.source], op, 1)?
            };
            slots.push(id);
            if i + 1 == producer {
                shared = out.push(id, Op::Take(cap), 1)?;
            }
        }
        for (name, id) in &self.outputs {
            out.outputs.push((name.clone(), slots[*id]));
        }
        for (i, line) in header.lines().enumerate() {
            if !line.trim().is_empty() {
                out.add_clause(i + 1, line)?;
            }
        }
        Ok(out)
    }
}

pub(super) fn optimize(
    mut dag: Graph,
    header: &str,
    stats: &mut SearchStats,
) -> Result<Graph, String> {
    // Producer indices are stable: each rewrite moves one take immediately
    // after its producer. Visit from right to left so earlier indices survive.
    for producer in (1..=dag.nodes.len()).rev() {
        if !matches!(
            dag.nodes[producer - 1].op,
            Op::Sort | Op::KeysByCount { .. }
        ) || dag.outputs.iter().any(|(_, slot)| *slot == producer)
        {
            continue;
        }
        let mut children = dag.nodes.iter().filter(|node| node.source == producer);
        let mut quotas = vec![];
        if !children.all(|n| match n.op {
            Op::Take(k) => {
                quotas.push(k);
                true
            }
            _ => false,
        }) || quotas.len() < 2
        {
            continue;
        }
        let cap = *quotas.iter().max().unwrap();
        let proposal = dag.project(producer, cap, header)?;
        stats.rank_alternatives += 1;
        if proposal.rank_cost() >= dag.rank_cost() {
            continue;
        }
        // A changed field must have a proof for its new strict path. The
        // declared input bound has to establish the outer quota as well.
        let covered = dag
            .outputs
            .iter()
            .zip(&proposal.outputs)
            .all(|((_, a), (name, b))| {
                dag.branch(*a) == proposal.branch(*b)
                    || proposal
                        .field_site(name, *b)
                        .is_some_and(|s| s.claim.is_projection())
            });
        if covered && proposal.analyze().safety == Safety::Safe {
            dag = proposal;
        }
    }
    Ok(dag)
}

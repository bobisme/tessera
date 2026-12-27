//! Untrusted proposals. Only the reparsed source is scored and sent for proof.
use crate::{Graph, Op, RankCost, parse};
use std::fmt::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Cost {
    pub ranks: RankCost,
    pub nodes: usize,
}

pub struct Proposal {
    pub graph: Graph,
    pub source: String,
    pub merged: usize,
    pub projections: Vec<(usize, usize)>,
}

impl Graph {
    pub fn search_cost(&self) -> Cost {
        Cost {
            ranks: self.rank_cost(),
            nodes: self.nodes.len(),
        }
    }

    pub fn has_contracts(&self) -> bool {
        !self.contracts.is_empty() || !self.helper_contracts.is_empty()
    }

    // Preserve even unused partial operations. Reuse a previous result only
    // when both operands and the operation agree after renumbering.
    fn merged(&self) -> Result<Self, String> {
        let mut dag = Graph::default();
        let mut slots = vec![0];
        for node in &self.nodes {
            let src = slots[node.source];
            let mut op = node.op.clone();
            if let Op::Binary(_, rhs) = &mut op {
                *rhs = slots[*rhs];
            }
            let id = if let Some(i) = dag.nodes.iter().position(|n| n.source == src && n.op == op) {
                i + 1
            } else {
                dag.push(src, op, 1)?
            };
            slots.push(id);
        }
        for (name, id) in &self.outputs {
            dag.outputs.push((name.clone(), slots[*id]));
        }
        Ok(dag)
    }

    fn groups(&self) -> Vec<(usize, usize)> {
        let uses = self.use_counts();
        let mut groups = vec![];
        for (i, n) in self.nodes.iter().enumerate().rev() {
            let id = i + 1;
            if !matches!(
                n.op,
                Op::Sort | Op::KeysByCount { .. } | Op::Reverse | Op::Positive
            ) || uses[id] < 2
            {
                continue;
            }
            let quotas = self
                .nodes
                .iter()
                .filter_map(|child| match child.op {
                    Op::Take(k) if child.source == id => Some(k),
                    _ => None,
                })
                .collect::<Vec<_>>();
            // Count all edges, including binary RHSs and returned slots.
            if quotas.len() == uses[id] {
                groups.push((id, *quotas.iter().max().unwrap()));
            }
        }
        groups
    }

    fn emit_search(&self, header: &str) -> String {
        let mut text = format!("{header}f(v0) ←\n");
        for (i, n) in self.nodes.iter().enumerate() {
            let expr = n.pipeline().replace('%', "v").replace('−', "-");
            writeln!(text, "  v{} ← {expr}", i + 1).unwrap();
        }
        let fields = self
            .outputs
            .iter()
            .map(|(name, id)| format!("{name}: v{id}"))
            .collect::<Vec<_>>();
        write!(text, "  ⟨ {} ⟩", fields.join(" ∥ ")).unwrap();
        text
    }

    /// Search merged and original graphs, trying the joint rewrite first.
    /// Descending producer order preserves earlier slot indices.
    pub fn proposals(&self, limit: usize) -> Result<Vec<Proposal>, String> {
        if !self.helper_contracts.is_empty() {
            return Err("cannot re-emit scoped helper contracts".into());
        }
        if self.nodes.len() > 32 || self.outputs.len() > 32 {
            return Err("optimizer supports up to 32 nodes and 32 fields".into());
        }
        let header = self
            .contracts
            .iter()
            .map(|c| match &c.output {
                _ if self.is_report() || self.is_quantile() => {
                    format!("{}\n", c.text.split_once(": ").unwrap().1)
                }
                None => format!("requires input {}\n", c.predicate),
                Some(name) => format!("ensures {name} {}\n", c.predicate),
            })
            .collect::<String>();
        let merged = self.merged()?;
        let mut seen = std::collections::BTreeSet::from([self.graph_request()]);
        let mut proposals = vec![];
        for base in [&merged, self] {
            let groups = base.groups();
            let all = (1usize << groups.len()) - 1;
            // With a small budget include plain sharing before partial projections.
            for mask in [all, 0].into_iter().chain((1..all).rev()) {
                if proposals.len() >= limit.min(32) {
                    return Ok(proposals);
                }
                let mut rewritten = None;
                let mut projections = vec![];
                for (bit, &(id, k)) in groups.iter().enumerate() {
                    if mask & (1 << bit) != 0 {
                        rewritten = Some(rewritten.as_ref().unwrap_or(base).project(id, k, "")?);
                        projections.push((id, k));
                    }
                }
                let source = rewritten.as_ref().unwrap_or(base).emit_search(&header);
                let graph = parse(&source)?;
                graph.preserve(self)?;
                self.preserve(&graph)?;
                if seen.insert(graph.graph_request()) {
                    proposals.push(Proposal {
                        graph,
                        source,
                        merged: self.nodes.len() - base.nodes.len(),
                        projections,
                    });
                }
            }
            if merged.nodes.len() == self.nodes.len() {
                break;
            }
        }
        Ok(proposals)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reparse_combined_rewrites_and_renumber_binary_edges() {
        let g = parse(
            "f(x) ←
  a ← x → sort → take(2)
  b ← x → sort → take(4)
  c ← x → sum
  d ← x → sum
  ⟨α: a β: b diff: c - d⟩",
        )
        .unwrap();
        let proposals = g.proposals(8).unwrap();
        assert!(proposals.len() >= 2);
        assert_eq!(proposals[0].merged, 2);
        assert_eq!(proposals[0].graph.rank_cost().bounded_entries, 4);
        assert_eq!(proposals[0].projections.len(), 1);
        for p in proposals {
            for input in [vec![], vec![1, 2, 3], vec![8, 3, -1, 1, 0]] {
                assert_eq!(
                    g.run(input.clone(), false).ok(),
                    p.graph.run(input, false).ok()
                );
            }
        }
    }

    #[test]
    fn never_project_a_rank_read_by_another_operation() {
        for field in ["r", "x + r"] {
            let g = parse(&format!(
                "f(x) ←\n  r ← x → sort\n  ⟨a: r → take(2) b: r → take(4) c: {field}⟩"
            ))
            .unwrap();
            assert!(g.proposals(32).unwrap().is_empty());
        }
    }

    #[test]
    fn independent_fanouts_and_search_bound() {
        let g = parse(
            "f(x) ←
  a ← x → sort
  b ← x → positive → sort
  ⟨a1: a → take(1) a2: a → take(2) b1: b → take(2) b2: b → take(3)⟩",
        )
        .unwrap();
        assert!(g.proposals(0).unwrap().is_empty());
        assert_eq!(g.proposals(1).unwrap().len(), 1);
        let p = g.proposals(8).unwrap();
        assert_eq!(p.len(), 3);
        assert_eq!(
            p[0].graph.rank_cost(),
            RankCost {
                full: 0,
                bounded_entries: 5
            }
        );
        assert_eq!(p[1].graph.rank_cost().full, 1);
    }
}

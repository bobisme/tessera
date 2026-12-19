//! Product specifications have independent output clauses and a common domain.
//! First merge identical pure operations, then consider shared bounded ranks.
use super::super::{RECORD_REASON, field_header};
use super::{Graph, Library, Op, Safety, SearchStats, Synthesis, parse, spelling};
use std::fmt::Write;

impl Library {
    pub(super) fn record(
        &self,
        header: &str,
        spec: Graph,
        guided: bool,
        joint: bool,
    ) -> Result<Synthesis, String> {
        if !self.stages.is_empty() || !self.templates.is_empty() {
            return Err("multi-output synthesis currently requires primitive stages; omit --use and --learn".into());
        }
        let mut dag = Graph::default();
        let mut search = SearchStats::default();
        let mut candidates = 0;
        for (name, _) in &spec.outputs {
            let branch = self
                .search(&field_header(&spec, name)?, guided)
                .map_err(|e| format!("field {name}: {e}"))?;
            candidates += branch.candidates;
            search.transitions += branch.search.transitions;
            search.depths_skipped += branch.search.depths_skipped;
            search.pruned += branch.search.pruned;
            let g = branch.graph;
            let mut slot = 0;
            for op in g.pipeline_ops(0, g.outputs[0].1, 0, g.nodes.len())? {
                slot = if let Some(i) = dag
                    .nodes
                    .iter()
                    .position(|n| n.source == slot && n.op == op)
                {
                    search.shared += 1;
                    i + 1
                } else {
                    dag.push(slot, op, 1)?
                };
            }
            dag.outputs.push((name.clone(), slot));
        }
        search.before = dag.rank_cost();
        if joint {
            dag = super::joint::optimize(dag, header, &mut search)?;
        }
        search.after = dag.rank_cost();
        search.stages = dag.nodes.len();
        let uses = dag.use_counts();
        let mut expressions = vec!["xs".to_string()];
        let mut source = format!("{}\n\nf(xs) ←\n", header.trim_end());
        for (i, node) in dag.nodes.iter().enumerate() {
            let mut expr = format!("{} → {}", expressions[node.source], spelling(&node.op));
            if uses[i + 1] > 1 {
                let label = match (
                    &node.op,
                    node.source.checked_sub(1).map(|idx| &dag.nodes[idx].op),
                ) {
                    (Op::Frequencies, None) => "counts".to_string(),
                    (Op::Take(k), Some(Op::KeysByCount { descending: true })) => format!("top{k}"),
                    (Op::Take(k), Some(Op::KeysByCount { descending: false })) => {
                        format!("bottom{k}")
                    }
                    _ => format!("shared{}", i + 1),
                };
                writeln!(source, "  {label} ← {expr}").unwrap();
                expr = label;
            }
            expressions.push(expr);
        }
        for (i, (name, slot)) in dag.outputs.iter().enumerate() {
            source.push_str(if i == 0 { "  ⟨ " } else { "\n    " });
            write!(source, "{name}: {}", expressions[*slot]).unwrap();
        }
        source.push_str(" ⟩");
        let graph = parse(&source)?;
        if graph.nodes.len() != dag.nodes.len()
            || graph.analyze().safety != Safety::Safe
            || !graph
                .contracts
                .iter()
                .map(|c| (&c.output, c.predicate))
                .eq(spec.contracts.iter().map(|c| (&c.output, c.predicate)))
            || !graph
                .outputs
                .iter()
                .zip(&dag.outputs)
                .all(|((a, i), (b, j))| a == b && graph.branch(*i) == dag.branch(*j))
            || graph.outputs.len() != dag.outputs.len()
        {
            return Err("Shared program failed graph or contract rechecking".into());
        }
        Ok(Synthesis {
            source,
            graph,
            reason: RECORD_REASON,
            candidates,
            helpers: vec![],
            search,
        })
    }
}

impl Graph {
    pub(crate) fn branch(&self, mut slot: usize) -> Vec<Op> {
        let mut ops = vec![];
        while slot != 0 {
            let n = &self.nodes[slot - 1];
            ops.push(n.op.clone());
            slot = n.source;
        }
        ops.reverse();
        ops
    }
}

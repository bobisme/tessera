//! Bounded, shortest-first program search. Completeness admits the request;
//! only inferred postconditions and guard freedom admit a candidate.
use super::{Graph, Predicate, Specification, State, classify, interface};
use crate::contract::Clause;
use crate::{Op, Safety, parse};
mod backwards;
mod joint;
mod learning;
pub use joint::RankCost;
mod record;
mod template;
#[cfg(test)]
pub(super) use learning::discover;
pub use learning::{Discovery, Learned, learn};
use template::Template;

pub struct Synthesis {
    pub source: String,
    pub graph: Graph,
    pub reason: &'static str,
    pub candidates: usize,
    pub helpers: Vec<String>,
    pub search: SearchStats,
}

#[derive(Default, Debug)]
pub struct SearchStats {
    pub before: RankCost,
    pub after: RankCost,
    pub rank_alternatives: usize,
    pub transitions: usize,
    pub pruned: usize,
    pub depths_skipped: usize,
    pub stages: usize,
    pub shared: usize,
}

const MAX_STAGES: usize = 4;
const MAX_HELPERS: usize = 8;
const MAX_OPS: usize = 16;

pub fn synthesize(header: &str) -> Result<Synthesis, String> {
    Library::default().synthesize(header)
}

struct Stage {
    name: String,
    ops: Vec<Op>,
    clauses: Vec<Clause>,
}

fn spelling(op: &Op) -> String {
    match op {
        Op::Sort => "sort".into(),
        Op::Reverse => "reverse".into(),
        Op::Positive => "positive".into(),
        Op::Frequencies => "frequencies".into(),
        Op::KeysByCount { descending } => {
            format!("keysByCount({})", if *descending { "desc" } else { "asc" })
        }
        Op::Take(k) => format!("take({k})"),
        _ => unreachable!("linear vector stage"),
    }
}

#[derive(Default)]
pub struct Library {
    stages: Vec<Stage>,
    templates: Vec<(String, Template)>,
}

impl Library {
    pub fn contract_sites(&self) -> Vec<crate::verification::ContractSite> {
        self.templates
            .iter()
            .filter_map(|(name, t)| t.contract_site(name))
            .collect()
    }
    pub fn add(&mut self, name: &str, source: &str) -> Result<(), String> {
        crate::source::validate(name)?;
        if !crate::parser::helper_name(name)
            || self.stages.iter().any(|s| s.name == name)
            || self.templates.iter().any(|(n, _)| n == name)
        {
            return Err(format!(
                "invalid, reserved or duplicate helper name: {name}"
            ));
        }
        if self.stages.len() + self.templates.len() >= MAX_HELPERS {
            return Err("synthesis supports up to eight helpers".into());
        }
        let source = &crate::source::strip(source)?;
        if source.contains("(k, xs)") {
            self.templates.push((name.into(), Template::read(source)?));
            return Ok(());
        }
        self.stages.push(Self::checked(name, source)?);
        Ok(())
    }

    fn checked(name: &str, source: &str) -> Result<Stage, String> {
        let g = if source.contains('←') {
            interface(source)?
        } else {
            synthesize(source)?.graph
        };
        if g.outputs.len() != 1 {
            return Err(format!("helper {name} requires a single vector output"));
        }
        if !g.contracts.iter().any(|c| c.output.is_some()) {
            return Err(format!("helper {name} needs at least one output promise"));
        }
        let ops = g.pipeline_ops(0, g.outputs[0].1, 0, g.nodes.len())?;
        if ops.len() > MAX_OPS {
            return Err(format!("helper {name} exceeds 16 primitive stages"));
        }
        g.validate_component()?;
        Ok(Stage {
            name: name.into(),
            ops,
            clauses: g.contracts,
        })
    }

    pub fn synthesize(&self, header: &str) -> Result<Synthesis, String> {
        self.search(header, true)
    }

    pub fn enumerate(&self, header: &str) -> Result<Synthesis, String> {
        self.search(header, false)
    }

    /// Control: share identical nodes only, without changing any field path.
    pub fn local(&self, header: &str) -> Result<Synthesis, String> {
        let header = &crate::source::strip(header)?;
        if super::report_header(header) {
            return self.search(header, true);
        }
        if header.contains('←') {
            return Err("synth expects a standalone contract header".into());
        }
        let spec =
            super::record_header(header)?.ok_or("--no-joint requires a multi-output header")?;
        self.record(header, spec, true, false)
    }

    fn search(&self, header: &str, guided: bool) -> Result<Synthesis, String> {
        let header = &crate::source::strip(header)?;
        if crate::quantile::present(header) {
            if !self.stages.is_empty() || !self.templates.is_empty() || !guided {
                return Err("rank properties require built-in search".into());
            }
            return crate::quantile::synthesize(header);
        }
        if super::report_header(header) {
            if !self.stages.is_empty() || !self.templates.is_empty() || !guided {
                return Err("scalar reports use built-in formulas without search overrides".into());
            }
            return super::report::synthesize(header);
        }
        if header.contains('←') {
            return Err(
                "synth expects a standalone contract header without an implementation".into(),
            );
        }
        if let Some(record) = super::record_header(header)? {
            return self.record(header, record, guided, true);
        }
        let spec = interface(header)?;
        let reason = match classify(&spec)? {
            Specification::Report => unreachable!("reports handled before vector search"),
            Specification::Complete(reason) => reason,
            Specification::Ambiguous {
                input,
                first,
                second,
            } => {
                return Err(format!(
                    "Ambiguous: {input:?} permits both {first:?} and {second:?}. Review alternatives with spec --repair."
                ));
            }
            Specification::NoOutput { input, reason } => {
                return Err(format!("No valid output for input {input:?}. {reason}"));
            }
            Specification::Inconclusive { tested } => {
                return Err(format!(
                    "Completeness inconclusive after {tested} admitted test cases."
                ));
            }
        };
        // The quota comes only from a declared exact output length. Input
        // requirements are never invented to make a partial candidate work.
        let quota = spec.contracts.iter().find_map(|c| match c.predicate {
            Predicate::Length(n) if c.output.is_some() => Some(n),
            _ => None,
        });
        let mut instances = Vec::new();
        if let Some(k) = quota {
            for (name, t) in &self.templates {
                instances.push(Self::checked(name, &t.render(name, Some(k)))?);
            }
        }
        let helper_count = self.stages.len() + instances.len();
        let filtered = spec.contracts.iter().any(|c| {
            matches!(
                c.predicate,
                Predicate::SmallestPositive | Predicate::LargestPositive
            )
        });
        let limit = MAX_STAGES + usize::from(filtered);
        let ranking = spec
            .contracts
            .iter()
            .any(|c| matches!(c.predicate, Predicate::Frequent(_)));
        let primitives = filtered
            .then_some(Op::Positive)
            .into_iter()
            .chain(quota.map(Op::Take))
            .chain([Op::Reverse, Op::Sort])
            .chain(
                ranking
                    .then_some([
                        Op::Frequencies,
                        Op::KeysByCount { descending: true },
                        Op::KeysByCount { descending: false },
                    ])
                    .into_iter()
                    .flatten(),
            )
            .map(|op| Stage {
                name: spelling(&op),
                ops: vec![op],
                clauses: vec![],
            })
            .collect::<Vec<_>>();
        let stages = self
            .stages
            .iter()
            .chain(&instances)
            .chain(&primitives)
            .collect::<Vec<_>>();
        let mut guide = quota
            .filter(|_| guided)
            .and_then(|k| backwards::Guide::new(&spec, k));
        let mut search = SearchStats::default();
        let mut candidates = 0;
        // Backward feasibility ignores call requirements. If the forward
        // pass rules out every path at this depth, try the next depth.
        let first = if guide.is_some() { 1 } else { limit };
        for depth in first..=limit {
            if let Some(g) = &mut guide {
                let reachable = g.extend(&stages);
                search.transitions = g.transitions;
                if !reachable {
                    search.depths_skipped += 1;
                    continue;
                }
            }
            let mut frontier = vec![Vec::<usize>::new()];
            while !frontier.is_empty() {
                let mut next = Vec::new();
                'search: for path in frontier {
                    candidates += 1;
                    let mut graph = Graph::default();
                    let mut state = State::new();
                    state.assume(&spec)?;
                    let mut slot = 0;
                    for &id in &path {
                        let stage = stages[id];
                        for op in &stage.ops {
                            slot = graph.push(slot, op.clone(), 1)?;
                            // A later stage cannot prevent an earlier strict take from failing.
                            if state.step(&graph, slot - 1).is_err() || !state.guards.is_empty() {
                                continue 'search;
                            }
                        }
                    }
                    if graph.ty(slot) == crate::Ty::Vector
                        && spec
                            .contracts
                            .iter()
                            .filter(|c| c.output.is_some())
                            .all(|c| state.establishes(slot, c.predicate))
                    {
                        let (source, helpers) = Self::emit(header, &path, &stages, helper_count);
                        // Check the actual emitted program through the normal parser
                        // and analyzer before returning its graph to the planner.
                        let graph = parse(&source)?;
                        let unchanged =
                            graph.contracts.len() == spec.contracts.len()
                                && graph.contracts.iter().zip(&spec.contracts).all(|(a, b)| {
                                    a.output == b.output && a.predicate == b.predicate
                                });
                        if !unchanged || graph.analyze().safety != Safety::Safe {
                            return Err("Generated source failed contract rechecking".into());
                        }
                        return Ok(Synthesis {
                            source,
                            graph,
                            reason,
                            candidates,
                            helpers,
                            search: SearchStats {
                                stages: path.len(),
                                ..search
                            },
                        });
                    }
                    if path.len() == depth {
                        continue;
                    }
                    for (i, s) in stages.iter().enumerate() {
                        if s.ops.is_empty() || s.ops[0].output(graph.ty(slot), &graph).is_err() {
                            continue;
                        }
                        if guide
                            .as_ref()
                            .is_some_and(|g| !g.allows(depth - path.len(), i, &state, slot))
                        {
                            search.pruned += 1;
                            continue;
                        }
                        // Check the call boundary before enqueueing a path. Every
                        // extension in this grammar preserves or reduces length.
                        if s.clauses
                            .iter()
                            .any(|c| match (c.output.as_ref(), c.predicate) {
                                (None, p) => !state.establishes(slot, p),
                                (Some(_), Predicate::Length(n)) => quota.is_some_and(|k| n < k),
                                _ => false,
                            })
                        {
                            continue;
                        }
                        if i >= helper_count
                            && match s.ops[0] {
                                Op::Reverse => path.last() == Some(&i),
                                _ => path.contains(&i),
                            }
                        {
                            continue;
                        }
                        let mut extended = path.clone();
                        extended.push(i);
                        next.push(extended);
                    }
                }
                // At equal call depth prefer shorter expansions, then more helper calls.
                if helper_count > 0 {
                    next.sort_by_key(|p| {
                        (
                            p.iter().map(|&i| stages[i].ops.len()).sum::<usize>(),
                            p.iter().filter(|&&i| i >= helper_count).count(),
                        )
                    });
                }
                frontier = next;
            }
        }
        Err(format!(
            "No guard-free implementation found in {candidates} candidates (limit {limit} stages)."
        ))
    }

    fn emit(
        header: &str,
        path: &[usize],
        stages: &[&Stage],
        helper_count: usize,
    ) -> (String, Vec<String>) {
        let mut source = header.trim_end().to_string();
        let mut definitions = String::new();
        let mut helpers = Vec::new();
        for (_, s) in stages[..helper_count]
            .iter()
            .enumerate()
            .filter(|(i, _)| path.contains(i))
        {
            helpers.push(s.name.clone());
            for c in &s.clauses {
                let (kind, target) = if c.output.is_some() {
                    ("ensures", "result")
                } else {
                    ("requires", "input")
                };
                source.push_str(&format!("\n{kind} {}.{target} {}", s.name, c.predicate));
            }
            definitions.push_str(&format!("{}(xs) ← xs", s.name));
            for op in &s.ops {
                definitions.push_str(&format!(" → {}", spelling(op)));
            }
            definitions.push('\n');
        }
        source.push_str(&format!("\n\n{definitions}f(xs) ← xs"));
        for &id in path {
            source.push_str(&format!(" → {}", stages[id].name));
        }
        (source, helpers)
    }
}

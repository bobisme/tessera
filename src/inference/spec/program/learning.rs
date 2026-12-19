//! Description-length selection over linear regions of the typed DAG.
use super::{Graph, Library, MAX_HELPERS, MAX_OPS, Op, State, parse, spelling};
use std::collections::BTreeMap;

pub struct Learned {
    pub name: String,
    pub source: String,
    pub uses: usize,
    pub cost: usize,
    pub saved: usize,
}

pub struct Discovery {
    pub before: usize,
    pub after: usize,
    pub helpers: Vec<Learned>,
}

impl Discovery {
    pub fn library(&self) -> Result<Library, String> {
        let mut library = Library::default();
        for h in &self.helpers {
            library.add(&h.name, &h.source)?;
        }
        Ok(library)
    }
}

struct Candidate {
    source: String,
    graph: Graph,
    width: usize,
    cost: usize,
    starts: Vec<usize>,
}

fn units(op: &Op) -> usize {
    1 + usize::from(matches!(op, Op::Take(_)))
}

impl Candidate {
    fn infer(chain: &str, width: usize) -> Option<Self> {
        // Infer on a fresh argument. No caller facts or declared promises
        // are transferred to a mined definition.
        let body = format!("component(xs) ← xs → {chain}");
        let s = parse(&body).ok()?.suggest().ok()?;
        if !s.remaining.is_empty() || s.promises.is_empty() {
            return None;
        }
        let header = s
            .requirements
            .into_iter()
            .chain(s.promises)
            .collect::<Vec<_>>()
            .join("\n");
        let source = format!("{header}\n\n{body}");
        let graph = parse(&source).ok()?;
        graph.validate_component().ok()?;
        // Definition marker, body, contract clauses and one validation charge.
        let cost = 2 + width + graph.contracts.len();
        Some(Self {
            source,
            graph,
            width,
            cost,
            starts: vec![],
        })
    }

    fn score(&self, used: &[bool]) -> Option<(usize, Vec<usize>)> {
        // For one candidate all intervals have the same length, so earliest
        // finish gives a maximum-cardinality disjoint set.
        let mut end = 0;
        let mut starts = vec![];
        for &i in &self.starts {
            let next = i + self.graph.nodes.len();
            if i >= end && !used[i..next].contains(&true) {
                starts.push(i);
                end = next;
            }
        }
        let saved = (self.width - 1) * starts.len();
        (saved > self.cost).then(|| (saved - self.cost, starts))
    }
}

/// Count each graph once per supplied corpus entry. Inputs are never edited.
pub fn learn(corpus: &[Graph]) -> Result<Discovery, String> {
    let mut candidates = BTreeMap::new();
    let mut before = 0;
    let mut offset = 0;
    for (index, g) in corpus.iter().enumerate() {
        let uses = g.use_counts();
        let mut state = State::new();
        let context = |e: String| format!("program {}: {e}", index + 1);
        state.assume(g).map_err(context)?;
        for (i, node) in g.nodes.iter().enumerate() {
            before += units(&node.op);
            let mut chain = String::new();
            let mut width = 0;
            for (j, n) in g.nodes[i..].iter().take(MAX_OPS).enumerate() {
                if !matches!(n.op, Op::Sort | Op::Reverse | Op::Positive | Op::Take(_)) {
                    break;
                }
                if j > 0 {
                    if n.source != i + j || uses[n.source] != 1 {
                        break;
                    }
                    chain.push_str(" → ");
                }
                chain.push_str(&spelling(&n.op));
                width += units(&n.op);
                if j == 0 {
                    continue;
                }
                let Some(c) = candidates
                    .entry(chain.clone())
                    .or_insert_with(|| Candidate::infer(&chain, width))
                else {
                    continue;
                };
                // Check before stepping through this occurrence. Its own
                // successful take cannot retroactively justify its domain.
                if c.graph
                    .contracts
                    .iter()
                    .all(|r| r.output.is_some() || state.establishes(node.source, r.predicate))
                {
                    c.starts.push(offset + i);
                }
            }
            state.step(g, i).map_err(context)?;
        }
        offset += g.nodes.len();
    }
    // A popular short prefix can hide several more valuable long chains.
    // Retry without each initial winner, at most eight extra passes.
    let pool: Vec<_> = candidates
        .into_values()
        .flatten()
        .filter(|c| c.starts.len() * (c.width - 1) > c.cost)
        .collect();
    let (mut best, initial) = select(&pool, offset, before, None);
    for id in initial {
        let (alternate, _) = select(&pool, offset, before, Some(id));
        if alternate.after < best.after {
            best = alternate;
        }
    }
    Ok(best)
}

fn select(
    pool: &[Candidate],
    nodes: usize,
    before: usize,
    exclude: Option<usize>,
) -> (Discovery, Vec<usize>) {
    let mut used = vec![false; nodes];
    let mut selected = vec![];
    let mut result = Discovery {
        before,
        after: before,
        helpers: vec![],
    };
    for rank in 1..=MAX_HELPERS {
        let Some((id, (saved, starts))) = pool
            .iter()
            .enumerate()
            .rev()
            .filter(|(i, _)| Some(*i) != exclude)
            .filter_map(|(i, c)| Some((i, c.score(&used)?)))
            .max_by_key(|(_, (gain, _))| *gain)
        else {
            break;
        };
        selected.push(id);
        let c = &pool[id];
        for &i in &starts {
            used[i..i + c.graph.nodes.len()].fill(true);
        }
        result.after -= saved;
        let name = format!("learned{rank}");
        result.helpers.push(Learned {
            source: c
                .source
                .replacen("component(xs)", &format!("{name}(xs)"), 1),
            name,
            uses: starts.len(),
            cost: c.cost,
            saved,
        });
    }
    (result, selected)
}

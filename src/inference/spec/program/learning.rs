//! Description-length selection over linear regions of the typed DAG.
use super::{Graph, Library, MAX_HELPERS, MAX_OPS, Op, State, Template, parse, spelling};
use std::collections::{BTreeMap, BTreeSet};

pub struct Learned {
    pub name: String,
    pub source: String,
    pub uses: usize,
    pub cost: usize,
    pub saved: usize,
    /// Distinct observed bindings in the selected calls. Empty for fixed helpers.
    pub quotas: Vec<usize>,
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
}

struct Proposal {
    source: String,
    nodes: usize,
    cost: usize,
    gain_per_call: usize,
    sites: Vec<(usize, Option<usize>)>,
}

struct Score {
    saved: usize,
    starts: Vec<usize>,
    quotas: BTreeSet<usize>,
}

// Group only the canonical abstractions of already checked instances.
// A different operator, order or invariant promise produces a different key.
fn proposals(candidates: impl Iterator<Item = Candidate>, generalize: bool) -> Vec<Proposal> {
    let mut pool = vec![];
    let mut families = BTreeMap::new();
    for c in candidates {
        let nodes = c.graph.nodes.len();
        if generalize && let Some((t, k)) = Template::abstract_graph(&c.graph) {
            let source = t.render("component", None);
            let family = families.entry(source.clone()).or_insert_with(|| Proposal {
                source,
                nodes,
                cost: c.cost + 1,
                gain_per_call: c.width - 2,
                sites: vec![],
            });
            family.sites.extend(c.starts.iter().map(|&i| (i, Some(k))));
        }
        if c.starts.len() * (c.width - 1) > c.cost {
            pool.push(Proposal {
                source: c.source,
                nodes,
                cost: c.cost,
                gain_per_call: c.width - 1,
                sites: c.starts.into_iter().map(|i| (i, None)).collect(),
            });
        }
    }
    for mut family in families.into_values() {
        if family.sites.len() * family.gain_per_call > family.cost {
            family.sites.sort_unstable();
            pool.push(family);
        }
    }
    pool
}

impl Proposal {
    fn score(&self, used: &[bool]) -> Option<Score> {
        // For one candidate all intervals have the same length, so earliest
        // finish gives a maximum-cardinality disjoint set.
        let mut end = 0;
        let mut starts = vec![];
        let mut quotas = BTreeSet::new();
        for &(i, binding) in &self.sites {
            let next = i + self.nodes;
            if i >= end && !used[i..next].contains(&true) {
                starts.push(i);
                if let Some(k) = binding {
                    quotas.insert(k);
                }
                end = next;
            }
        }
        let saved = self.gain_per_call * starts.len();
        // A previous winner may have consumed all but one binding.
        (saved > self.cost && quotas.len() != 1).then(|| Score {
            saved: saved - self.cost,
            starts,
            quotas,
        })
    }
}

/// Count each graph once per supplied corpus entry. Inputs are never edited.
pub fn learn(corpus: &[Graph]) -> Result<Discovery, String> {
    discover(corpus, true)
}

pub(crate) fn discover(corpus: &[Graph], generalize: bool) -> Result<Discovery, String> {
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
                if !matches!(
                    n.op,
                    Op::Sort
                        | Op::Reverse
                        | Op::Positive
                        | Op::Take(_)
                        | Op::Frequencies
                        | Op::KeysByCount { .. }
                ) {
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
                if j == 0 || g.ty(i + j + 1) != crate::Ty::Vector {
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
    let pool = proposals(candidates.into_values().flatten(), generalize);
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
    pool: &[Proposal],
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
        let Some((
            id,
            Score {
                saved,
                starts,
                quotas,
            },
        )) = pool
            .iter()
            .enumerate()
            .rev()
            .filter(|(i, _)| Some(*i) != exclude)
            .filter_map(|(i, c)| Some((i, c.score(&used)?)))
            .max_by_key(|(_, score)| score.saved)
        else {
            break;
        };
        selected.push(id);
        let c = &pool[id];
        for &i in &starts {
            used[i..i + c.nodes].fill(true);
        }
        result.after -= saved;
        let name = format!("learned{rank}");
        result.helpers.push(Learned {
            source: c.source.replacen("component(", &format!("{name}("), 1),
            name,
            quotas: quotas.into_iter().collect(),
            uses: starts.len(),
            cost: c.cost,
            saved,
        });
    }
    (result, selected)
}

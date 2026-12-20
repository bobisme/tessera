//! Transfer an observed split by rank. Neither the training graph nor its
//! question count is evidence about the target.
use super::{Choice, DecisionBlock, Interview, Optima, components};
use std::collections::BTreeSet;
mod alternating;
mod branching;
mod middle;
pub use alternating::AlternatingInterview;
pub use middle::{InternalInterview, MiddleInterview};
mod widths;
pub use branching::{Boundary, CutChallenge, CutFormula, LayerInterview, QuestionTree, Separator};
use branching::{Mode, Order};
pub use widths::WidthInterview;

/// Fractions of possible cut positions sent to the first child.
#[derive(Default, Debug, Clone)]
pub struct QuestionBook {
    splits: Vec<(usize, usize)>,
    roles: Vec<(u8, u8)>,
    mode: Mode,
    // From an exact tree: a high answer on the side with predecessors
    // and a low answer on the side with successors.
    hard_cut: bool,
    formulas: Vec<CutFormula>,
    conditional: bool,
}

#[derive(Debug)]
pub struct Replay {
    pub interview: Interview,
    /// Accepted chain split per block.
    pub applied: Vec<Option<(usize, usize)>>,
    /// Accepted branching certificate per block.
    pub separators: Vec<Option<Separator>>,
    /// Per block, one hard schedule as (representative output, value)
    /// pairs. Each representative can vary without changing the others.
    pub hard_cases: Vec<Option<Vec<(usize, i64)>>>,
    /// Independently checked lower bounds from synthesized schedules.
    pub boundaries: Vec<Option<Boundary>>,
    pub pivots_checked: usize,
    pub rejected: usize,
}

struct Orders {
    component: Vec<usize>,
    binary: Vec<bool>,
    successors: Vec<Vec<usize>>,
    incoming: Vec<usize>,
    minimum: Vec<i128>,
}

impl Orders {
    fn new(set: &Optima<'_>) -> Self {
        let component = components(set);
        let y = set.values();
        let up = set.distances(&y, 0, false);
        let down = set.distances(&y, 0, true);
        let binary = up
            .iter()
            .zip(&down)
            .map(|(a, b)| a + b == 1)
            .collect::<Vec<_>>();
        let mut successors = vec![vec![]; y.len()];
        let mut incoming = vec![0; y.len()];
        // At the simultaneous lower endpoints each free value is lo + bit.
        // A tight edge i -> j imposes bit[j] <= bit[i]. Positive slack
        // imposes nothing between binary endpoints.
        for e in &set.edges {
            let (i, j) = (e.from, e.to);
            let (a, b) = (component[i], component[j]);
            if a != b && binary[i] && binary[j] && y[j] - down[j] - (y[i] - down[i]) == e.weight {
                successors[b].push(a);
                incoming[a] += 1;
            }
        }
        Self {
            minimum: y.iter().zip(&down).map(|(v, d)| v - d).collect(),
            component,
            binary,
            successors,
            incoming,
        }
    }

    // Every comparison must go strictly from low to high. Otherwise
    // changing one endpoint alone could violate it. Check before chain()
    // consumes the incoming degrees. Collapsed copies move together.
    fn hard_case(&self, b: &DecisionBlock) -> Option<Vec<(usize, i64)>> {
        let mut vertices = BTreeSet::new();
        for &c in &b.choices {
            let Choice::Output(i) = c else { return None };
            if !self.binary[i + 1] {
                return None;
            }
            vertices.insert(self.component[i + 1]);
        }
        if vertices.len() != b.spanning.len() {
            return None;
        }
        let mut witness = Vec::with_capacity(vertices.len());
        for &v in &vertices {
            let high = self.incoming[v] > 0;
            if self.successors[v]
                .iter()
                .any(|j| high || !vertices.contains(j) || self.incoming[*j] == 0)
            {
                return None;
            }
            witness.push((
                v - 1,
                i64::try_from(self.minimum[v] + i128::from(high)).ok()?,
            ));
        }
        Some(witness)
    }

    // A unique topological order makes the normalized values one chain.
    // Blocks are disjoint; each is visited only once per analysis.
    fn chain(&mut self, b: &DecisionBlock) -> Option<Vec<usize>> {
        let mut vertices = BTreeSet::new();
        for &c in &b.choices {
            if let Choice::Output(i) = c {
                if !self.binary[i + 1] {
                    return None;
                }
                vertices.insert(self.component[i + 1]);
            }
        }
        let mut ready = vertices
            .iter()
            .copied()
            .filter(|&v| self.incoming[v] == 0)
            .collect::<Vec<_>>();
        let mut order = vec![];
        while ready.len() == 1 {
            let v = ready.pop().unwrap();
            order.push(v);
            for &j in &self.successors[v] {
                self.incoming[j] -= 1;
                if self.incoming[j] == 0 {
                    ready.push(j);
                }
            }
        }
        (order.len() == vertices.len() && order.len() == b.spanning.len()).then_some(order)
    }
}

fn split((p, q): (usize, usize), cuts: usize) -> usize {
    // Round half up, keeping both children nonempty.
    (((p as u128 * cuts as u128 + q as u128 / 2) / q as u128) as usize).clamp(1, cuts - 1)
}

// A certificate for every subchain length, including those reached after
// a different earlier answer. Each child fits in one fewer binary question.
fn checked(rule: (usize, usize), n: usize) -> bool {
    (2..=n + 1).all(|m| {
        let k = split(rule, m);
        let capacity = 1usize << (m - 1).ilog2();
        k.max(m - k) <= capacity
    })
}

impl QuestionBook {
    /// A hand-written control for separating recognition from learning.
    pub fn bisection() -> Self {
        Self {
            splits: vec![(1, 2)],
            ..Self::default()
        }
    }
    /// Control: check only the pivot maximizing the smaller forced set.
    pub fn balanced() -> Self {
        Self {
            mode: Mode::Balanced,
            ..Self::bisection()
        }
    }
    /// Control: try every possible separator in component index order.
    pub fn all_separators() -> Self {
        Self {
            mode: Mode::All,
            ..Self::bisection()
        }
    }
    /// Immediate predecessor and successor counts, capped at two and
    /// sorted so reversing the entire order preserves the signature.
    pub fn roles(&self) -> &[(u8, u8)] {
        &self.roles
    }
    /// Extract the all-questions pattern only from a solved tree whose
    /// hardest transcript supports every one-component alternative.
    pub fn learn_hard_case(&mut self, tree: &QuestionTree) -> bool {
        if !tree.has_hard_cut() {
            return false;
        }
        self.hard_cut = true;
        true
    }
    pub fn splits(&self) -> &[(usize, usize)] {
        &self.splits
    }

    /// Learn only from exact ordinary search results. Do not import
    /// witnesses, rule indices, or costs from the training instance.
    pub fn learn(&mut self, set: &Optima<'_>, budget: usize) -> Result<Interview, String> {
        let plan = set.interview(budget)?;
        let mut orders = Orders::new(set);
        for b in &plan.blocks {
            if b.lower != b.upper || b.spanning.len() < 3 {
                continue;
            }
            let Choice::Output(i) = b.first else {
                continue;
            };
            let Some(chain) = orders.chain(b) else {
                if let Some(order) = Order::new(&orders, b)
                    && let Some(pivot) = order.index(orders.component[i + 1])
                    && order.certify(pivot).is_some()
                {
                    let role = order.role(pivot);
                    if !self.roles.contains(&role) {
                        self.roles.push(role);
                    }
                }
                continue;
            };
            let Some(rank) = chain.iter().position(|&v| v == orders.component[i + 1]) else {
                continue;
            };
            let (p, q) = (rank + 1, chain.len() + 1);
            let (mut a, mut d) = (p, q);
            while d != 0 {
                (a, d) = (d, a % d);
            }
            let rule = (p / a, q / a);
            if !self.splits.contains(&rule) {
                self.splits.push(rule);
            }
        }
        Ok(plan)
    }

    /// Each accepted rule closes the gap to the target's structural
    /// lower bound. Unrecognized or rejected blocks retain minimax search.
    pub fn plan(&self, set: &Optima<'_>, budget: usize) -> Result<Replay, String> {
        let branching = !self.roles.is_empty() || self.mode != Mode::Learned;
        let mut orders =
            (!self.splits.is_empty() || branching || self.hard_cut || !self.formulas.is_empty())
                .then(|| Orders::new(set));
        let mut left = budget;
        let mut blocks = vec![];
        let mut applied = vec![];
        let mut rejected = 0;
        let mut separators = vec![];
        let mut hard_cases = vec![];
        let mut boundaries = vec![];
        let mut pivots_checked = 0;
        for mut b in set.blocks() {
            let mut used = None;
            let mut separator = None;
            let mut hard = None;
            let mut boundary = None;
            if b.info.lower < b.info.upper
                && let Some(orders) = orders.as_mut()
            {
                if !self.formulas.is_empty()
                    && let Some(order) = Order::new(orders, &b.info)
                {
                    boundary = order.boundary(orders, &self.formulas, &mut b.info);
                }
                if b.info.lower == b.info.upper {
                    // The checked witness and strategy already agree.
                } else if self.hard_cut
                    && let Some(witness) = orders.hard_case(&b.info)
                {
                    b.info.lower = witness.len();
                    hard = Some(witness);
                } else if let Some(chain) = orders.chain(&b.info) {
                    // A certified branching strategy finishes each remaining
                    // chain by bisection, even without a trained chain split.
                    for rule in self
                        .splits
                        .iter()
                        .copied()
                        .chain(branching.then_some((1, 2)))
                    {
                        if !checked(rule, chain.len()) {
                            rejected += 1;
                            continue;
                        }
                        let pivot = split(rule, chain.len() + 1) - 1;
                        b.info.first = Choice::Output(chain[pivot] - 1);
                        b.info.upper = b.info.lower;
                        used = Some(rule);
                        break;
                    }
                } else if branching && let Some(order) = Order::new(orders, &b.info) {
                    for pivot in order.candidates(self.mode, &self.roles) {
                        pivots_checked += 1;
                        if let Some(proof) = order.certify(pivot) {
                            b.info.first = Choice::Output(proof.output);
                            b.info.lower = proof.depth();
                            b.info.upper = proof.depth();
                            separator = Some(proof);
                            break;
                        }
                        rejected += 1;
                    }
                }
            }
            separators.push(separator);
            hard_cases.push(hard);
            boundaries.push(boundary);
            applied.push(used);
            blocks.push(set.optimize_block(b, &mut left, 0)?);
        }
        Ok(Replay {
            interview: Interview {
                blocks,
                branches_examined: budget - left,
            },
            applied,
            separators,
            hard_cases,
            boundaries,
            pivots_checked,
            rejected,
        })
    }
}

//! Necessary conditions for selection, using the pool and pick laws.
//! The forward pass still checks every helper boundary and emitted body.
use super::{Graph, Op, Predicate::*, Stage, State};
use crate::inference::{Order, POSITIVE, Sign};

#[derive(Clone, Copy, PartialEq)]
struct Selection {
    positive: bool,
    // None means all occurrences in the pool are still present.
    pick: Option<Order>,
    order: Option<Order>,
}

impl Selection {
    fn matches(self, state: &State, slot: usize, k: usize) -> bool {
        let x = state.slots[slot];
        if self.order.is_some_and(|d| x.order != d) {
            return false;
        }
        match self.pick {
            None if self.positive => {
                x.dim == Some(POSITIVE) && x.input_submultiset && x.sign == Sign::Positive
            }
            None => state.permutation(x),
            Some(d) => {
                state.establishes(slot, Length(k))
                    && (if self.positive {
                        x.positive_selection
                    } else {
                        x.selection
                    }) == d
            }
        }
    }

    fn regress(self, op: &Op, k: usize, out: &mut Vec<Goal>) {
        let mut add = |g| {
            let g = Goal::Values(g);
            if !out.contains(&g) {
                out.push(g)
            }
        };
        match op {
            Op::Sort if self.order != Some(Order::Desc) => add(Self {
                order: None,
                ..self
            }),
            Op::Reverse => add(Self {
                order: self.order.map(|d| {
                    if d == Order::Asc {
                        Order::Desc
                    } else {
                        Order::Asc
                    }
                }),
                ..self
            }),
            // Under a minimum bound of k, larger takes may fail and smaller
            // ones permanently lose length. A repeated take k is identity.
            Op::Take(n)
                if *n == k
                    && let Some(d) = self.pick =>
            {
                if self.order.is_none_or(|order| order == d) {
                    add(Self {
                        pick: None,
                        order: Some(d),
                        ..self
                    });
                }
                add(self);
            }
            Op::Positive if self.positive => {
                if self.pick.is_none() {
                    add(Self {
                        positive: false,
                        ..self
                    });
                }
                add(self);
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Goal {
    Values(Selection),
    Ranked { desc: bool, exact: bool },
    Counts,
    Input,
}

impl Goal {
    fn matches(self, state: &State, slot: usize, k: usize) -> bool {
        match self {
            Self::Values(s) => s.matches(state, slot, k),
            Self::Ranked { desc, exact } => {
                state.slots[slot].ranked == Some(desc)
                    && (!exact || state.establishes(slot, Length(k)))
            }
            Self::Counts => state.slots[slot].input_counts,
            Self::Input => slot == 0,
        }
    }
    fn regress(self, op: &Op, k: usize, out: &mut Vec<Self>) {
        let goal = match (self, op) {
            (Self::Values(s), _) => return s.regress(op, k, out),
            (Self::Ranked { desc, .. }, Op::Take(n)) if *n == k => {
                Self::Ranked { desc, exact: false }
            }
            (Self::Ranked { desc, exact: false }, Op::KeysByCount { descending })
                if desc == *descending =>
            {
                Self::Counts
            }
            (Self::Counts, Op::Frequencies) => Self::Input,
            _ => return,
        };
        if !out.contains(&goal) {
            out.push(goal);
        }
    }
}

/// Layer r records the possible inputs to each first stage of an r-stage
/// suffix. Equal goals share the next expansion, regardless of suffix.
pub(super) struct Guide {
    k: usize,
    goals: Vec<Goal>,
    layers: Vec<Vec<Vec<Goal>>>,
    pub(super) transitions: usize,
}

impl Guide {
    pub(super) fn new(spec: &Graph, k: usize) -> Option<Self> {
        if k > 0
            && spec.contracts.len() == 5
            && spec
                .contracts
                .iter()
                .any(|c| matches!(c.predicate,DistinctCount(n) if n>=k))
            && let Some(desc) = spec.contracts.iter().find_map(|c| {
                if let Frequent(d) = c.predicate {
                    Some(d)
                } else {
                    None
                }
            })
        {
            return Some(Self {
                k,
                goals: vec![Goal::Ranked { desc, exact: true }],
                layers: vec![],
                transitions: 0,
            });
        }
        // Singleton order, fixed-size inputs and additional clauses can
        // admit shortcuts. Keep enumeration for those contracts.
        if k < 2 || spec.contracts.len() != 4 {
            return None;
        }
        let has = |p| {
            spec.contracts
                .iter()
                .any(|c| c.output.is_some() && c.predicate == p)
        };
        let (positive, pick) = [
            (Smallest, false, Order::Asc),
            (Largest, false, Order::Desc),
            (SmallestPositive, true, Order::Asc),
            (LargestPositive, true, Order::Desc),
        ]
        .into_iter()
        .find_map(|(p, pos, d)| has(p).then_some((pos, d)))?;
        let bound = if positive {
            PositiveCount(k)
        } else {
            AtLeast(k)
        };
        if !spec
            .contracts
            .iter()
            .any(|c| c.output.is_none() && c.predicate == bound)
        {
            return None;
        }
        let order = if has(Asc) {
            Order::Asc
        } else if has(Desc) {
            Order::Desc
        } else {
            return None;
        };
        let target = Selection {
            positive,
            pick: Some(pick),
            order: Some(order),
        };
        Some(Self {
            k,
            goals: vec![Goal::Values(target)],
            layers: vec![],
            transitions: 0,
        })
    }

    pub(super) fn extend(&mut self, stages: &[&Stage]) -> bool {
        let mut layer = Vec::with_capacity(stages.len());
        let mut earlier = vec![];
        for stage in stages {
            let mut needs = self.goals.clone();
            let mut prev = Vec::new();
            for op in stage.ops.iter().rev() {
                prev.clear();
                for goal in needs.drain(..) {
                    self.transitions += 1;
                    goal.regress(op, self.k, &mut prev);
                }
                std::mem::swap(&mut needs, &mut prev);
                if needs.is_empty() {
                    break;
                }
            }
            for &g in &needs {
                if !earlier.contains(&g) {
                    earlier.push(g);
                }
            }
            layer.push(needs);
        }
        self.layers.push(layer);
        self.goals = earlier;
        self.goals.contains(&Goal::Input)
            || self.goals.contains(&Goal::Values(Selection {
                positive: false,
                pick: None,
                order: None,
            }))
    }

    pub(super) fn allows(&self, remaining: usize, id: usize, state: &State, slot: usize) -> bool {
        self.layers[remaining - 1][id]
            .iter()
            .any(|g| g.matches(state, slot, self.k))
    }
}

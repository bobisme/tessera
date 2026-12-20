//! Eliminate extreme first questions. Solve short residual orders by matching.
use super::{Graph, MiddleInterview, Optima, QuestionBook};
use std::collections::BTreeMap;

type Remaining = Vec<usize>;

#[cfg(test)]
#[test]
fn check_unselected_pivots_too() {
    use crate::bounds::{BoundsPlan, Difference, Slot::*};
    let rule = |from, to| Difference {
        from,
        to,
        min: 0,
        max: 1,
    };
    let mut rules: Vec<_> = (0..4).map(|i| rule(Input(0), Output(i))).collect();
    rules.extend((0..3).map(|i| rule(Output(i), Output(i + 1))));
    let p = BoundsPlan::compile(1, 4, &rules).unwrap();
    let set = p
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&p, &[0], &[])
        .unwrap()
        .unwrap();
    let mut plan = QuestionBook::default()
        .internal(&set, 0, 5)
        .unwrap()
        .unwrap();
    plan.verify(&set, 0).unwrap();
    let root = plan.graph.all();
    let State::Ask { pivot, depth } = plan.states[&root] else {
        panic!()
    };
    let other = plan.graph.residual(&root, 3 - pivot, true);
    let removed = plan.states.remove(&other).unwrap();
    assert!(plan.verify(&set, 0).is_err());
    plan.states.insert(other, removed);
    plan.states.insert(
        root,
        State::Ask {
            pivot,
            depth: depth - 1,
        },
    );
    assert!(plan.verify(&set, 0).is_err());
}
#[derive(Debug, Clone)]
enum State {
    Finish(MiddleInterview),
    Ask { pivot: usize, depth: usize },
}
impl State {
    fn depth(&self) -> usize {
        match self {
            Self::Finish(p) => p.depth(),
            Self::Ask { depth, .. } => *depth,
        }
    }
}

#[derive(Debug, Clone)]
pub struct InternalInterview {
    graph: Graph,
    states: BTreeMap<Remaining, State>,
}

impl Graph {
    fn all(&self) -> Remaining {
        (0..self.outputs.len()).collect()
    }

    // Removing a down-set or up-set never breaks a path between
    // surviving vertices. Original edges suffice for all residuals.
    fn restrict(&self, key: &[usize]) -> Self {
        let mut index = vec![None; self.outputs.len()];
        for (i, &v) in key.iter().enumerate() {
            index[v] = Some(i);
        }
        let restrict = |edges: &[Vec<usize>]| {
            key.iter()
                .map(|&v| edges[v].iter().filter_map(|&j| index[j]).collect())
                .collect()
        };
        Self {
            outputs: key.iter().map(|&v| self.outputs[v]).collect(),
            before: restrict(&self.before),
            after: restrict(&self.after),
        }
    }

    fn residual(&self, key: &[usize], pivot: usize, high: bool) -> Remaining {
        let edges = if high { &self.after } else { &self.before };
        let mut fixed = vec![false; key.len()];
        let mut work = vec![pivot];
        fixed[pivot] = true;
        while let Some(i) = work.pop() {
            for &j in &edges[i] {
                if !fixed[j] {
                    fixed[j] = true;
                    work.push(j);
                }
            }
        }
        key.iter()
            .enumerate()
            .filter_map(|(i, &v)| (!fixed[i]).then_some(v))
            .collect()
    }

    fn best(
        &self,
        key: &[usize],
        states: &BTreeMap<Remaining, State>,
    ) -> Result<(usize, usize), String> {
        let mut best = None;
        for pivot in (0..key.len()).filter(|&i| self.middle(i)) {
            let mut worst = 0;
            for high in [false, true] {
                let child = self.residual(key, pivot, high);
                let cost = states.get(&child).ok_or("missing internal branch")?.depth();
                worst = worst.max(cost);
            }
            let candidate = (worst.checked_add(1).ok_or("invalid depth")?, pivot);
            if best.is_none_or(|x| candidate < x) {
                best = Some(candidate);
            }
        }
        best.ok_or_else(|| "missing internal pivot".into())
    }
}

impl QuestionBook {
    /// Exact search on binary output blocks of arbitrary height. The budget
    /// counts distinct residual orders including the root and matching leaves.
    /// Unsupported blocks and exhausted budgets return None, never estimates.
    pub fn internal(
        &self,
        set: &Optima<'_>,
        block: usize,
        budget: usize,
    ) -> Result<Option<InternalInterview>, String> {
        let Some(graph) = Graph::binary(set, block)? else {
            return Ok(None);
        };
        if budget == 0 {
            return Ok(None);
        }
        let mut states = BTreeMap::new();
        // Explicit postorder, one child at a time. A frame resumes at
        // the next (pivot,answer); keys shrink strictly along the stack.
        let mut stack = vec![(graph.all(), 0)];
        'visit: while let Some((key, mut cursor)) = stack.pop() {
            let g = graph.restrict(&key);
            let state = if g.short() {
                let plan = g.compile();
                plan.check()?;
                State::Finish(plan)
            } else {
                while cursor / 2 < key.len() {
                    let pivot = cursor / 2;
                    let high = cursor % 2 == 1;
                    cursor += 1;
                    if !g.middle(pivot) {
                        continue;
                    }
                    let child = g.residual(&key, pivot, high);
                    if !states.contains_key(&child) {
                        if stack.len() + states.len() + 1 >= budget {
                            return Ok(None);
                        }
                        stack.push((key, cursor));
                        stack.push((child, 0));
                        continue 'visit;
                    }
                }
                let (depth, pivot) = g.best(&key, &states)?;
                State::Ask { pivot, depth }
            };
            states.insert(key, state);
        }
        Ok(Some(InternalInterview { graph, states }))
    }
}

impl InternalInterview {
    pub fn depth(&self) -> usize {
        self.states[&self.graph.all()].depth()
    }
    pub fn states(&self) -> usize {
        self.states.len()
    }

    /// Replay all alternatives and check each matching and flip schedule.
    pub fn verify(&self, set: &Optima<'_>, block: usize) -> Result<(), String> {
        if Graph::binary(set, block)?.as_ref() != Some(&self.graph)
            || !self.states.contains_key(&self.graph.all())
        {
            return Err("different or missing root".into());
        }
        for (key, state) in &self.states {
            if key.windows(2).any(|w| w[0] >= w[1])
                || key.last().is_some_and(|&i| i >= self.graph.outputs.len())
            {
                return Err("invalid component list".into());
            }
            let g = self.graph.restrict(key);
            match state {
                State::Finish(p) if g.short() && g == p.graph => p.check()?,
                State::Ask { depth, pivot }
                    if !g.short() && g.best(key, &self.states)? == (*depth, *pivot) => {}
                _ => return Err("incorrect internal strategy".into()),
            }
        }
        Ok(())
    }

    pub fn next(&self, mut answers: &[i64]) -> Result<Option<(usize, [i64; 2])>, String> {
        let mut key = self.graph.all();
        loop {
            match &self.states[&key] {
                State::Finish(p) => return p.next(answers),
                State::Ask { pivot, .. } => {
                    let (i, low) = self.graph.outputs[key[*pivot]];
                    let Some((&v, rest)) = answers.split_first() else {
                        return Ok(Some((i, [low, low + 1])));
                    };
                    if v != low && v != low + 1 {
                        return Err("answer outside binary window".into());
                    }
                    key = self.graph.restrict(&key).residual(&key, *pivot, v != low);
                    answers = rest;
                }
            }
        }
    }
}

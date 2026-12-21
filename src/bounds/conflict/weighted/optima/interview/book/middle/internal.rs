//! Eliminate extreme first questions. Solve short residual orders by matching.
use super::{Graph, MiddleInterview, Optima, QuestionBook};
use std::collections::{BTreeMap, BTreeSet};
mod branches;
mod factors;
mod reuse;
use reuse::{Index, Transport};

type Remaining = Vec<usize>;

#[test]
fn reject_corrupt_residual_transports() {
    use crate::bounds::{BoundsPlan, Difference, Slot::*};
    let rule = |from, to| Difference {
        from,
        to,
        min: 0,
        max: 1,
    };
    let mut rules: Vec<_> = (0..11).map(|i| rule(Input(0), Output(i))).collect();
    for (a, b) in [(0, 1), (1, 2), (2, 3), (3, 4), (3, 5)] {
        rules.push(rule(Output(a), Output(b)));
        rules.push(rule(Output(b + 5), Output(if a == 0 { 0 } else { a + 5 })));
    }
    let p = BoundsPlan::compile(1, 11, &rules).unwrap();
    let set = p
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&p, &[0], &[])
        .unwrap()
        .unwrap();
    let plan = QuestionBook::default()
        .internal(&set, 0, 100)
        .unwrap()
        .unwrap();
    plan.verify(&set, 0).unwrap();
    assert_eq!(plan.next(&[]).unwrap().unwrap().0, 0);
    let key: Vec<_> = (6..=10).collect();
    let State::Reuse(t) = &plan.states[&key] else {
        panic!()
    };
    assert!(t.reversed && matches!(plan.states[&t.source], State::Ask { .. }));
    for mutation in 0..5 {
        let mut bad = plan.clone();
        let Some(State::Reuse(t)) = bad.states.get_mut(&key) else {
            panic!()
        };
        match mutation {
            0 => t.image[0] = t.image[1],
            1 => t.image.swap(0, 1),
            2 => t.reversed = false,
            3 => t.depth += 1,
            _ => t.source.clone_from(&key),
        }
        assert!(bad.verify(&set, 0).is_err());
    }
}

#[cfg(test)]
#[test]
fn coverage_requires_both_neighborhoods_and_can_change_after_an_answer() {
    // 2,3 share a successor but differ on predecessor 1. Asking 5
    // low removes 1, at which point they become twins. Vertex 6 still
    // has a different successor despite equal in/out degrees.
    let mut graph = Graph {
        outputs: (0..9).map(|i| (i, 0)).collect(),
        before: vec![vec![]; 9],
        after: vec![vec![]; 9],
    };
    for (i, j) in [
        (0, 2),
        (0, 3),
        (0, 6),
        (1, 3),
        (1, 5),
        (2, 4),
        (3, 4),
        (4, 8),
        (5, 7),
        (6, 7),
    ] {
        graph.before[j].push(i);
        graph.after[i].push(j);
    }
    assert_eq!(graph.representatives(), [2, 3, 4, 5, 6]);
    assert!(graph.check_coverage(&[2, 4, 5, 6]).is_err());
    let child = graph.restrict(&graph.residual(&graph.all(), 5, false));
    assert_eq!(child.representatives(), [1, 3, 4]);
    child.check_coverage(&[2, 3, 4]).unwrap();
    assert!(child.check_coverage(&[1, 3]).is_err());
    assert!(child.check_coverage(&[1, 2, 3, 4]).is_err());
}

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
    // An extra minimum breaks chain reversal, leaving two genuine choices.
    let mut rules: Vec<_> = (0..5).map(|i| rule(Input(0), Output(i))).collect();
    rules.extend((0..3).map(|i| rule(Output(i), Output(i + 1))));
    rules.push(rule(Output(4), Output(1)));
    let p = BoundsPlan::compile(1, 5, &rules).unwrap();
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
    Reuse(Transport),
    Product { parts: Vec<Remaining>, depth: usize },
    Ask { pivot: usize, depth: usize },
}
impl State {
    fn depth(&self) -> usize {
        match self {
            Self::Finish(p) => p.depth(),
            Self::Reuse(t) => t.depth,
            Self::Ask { depth, .. } | Self::Product { depth, .. } => *depth,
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
        // Small factors should not need a root-sized inverse map.
        if key.len() < self.outputs.len() / 16 {
            let restrict = |edges: &[Vec<usize>]| {
                key.iter()
                    .map(|&v| {
                        edges[v]
                            .iter()
                            .filter_map(|j| key.binary_search(j).ok())
                            .collect()
                    })
                    .collect()
            };
            return Self {
                outputs: key.iter().map(|&i| self.outputs[i]).collect(),
                before: restrict(&self.before),
                after: restrict(&self.after),
            };
        }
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

    fn representatives(&self) -> Vec<usize> {
        let classes = self.branch_classes();
        let mut seen = BTreeSet::new();
        (0..self.outputs.len())
            .filter(|&i| self.middle(i) && seen.insert(classes[i]))
            .collect()
    }

    // Reconstruct checked permutations covering every omitted pivot.
    fn check_coverage(&self, reps: &[usize]) -> Result<(), String> {
        let classes = self.branch_classes();
        let mut covered = BTreeSet::new();
        for &i in reps {
            if i >= self.outputs.len() || !self.middle(i) || !covered.insert(classes[i]) {
                return Err("invalid pivot representative".into());
            }
        }
        for (i, class) in classes.iter().enumerate() {
            if self.middle(i) && !covered.contains(class) {
                return Err("unrepresented internal pivot".into());
            }
        }
        Ok(())
    }

    fn best(
        &self,
        key: &[usize],
        states: &BTreeMap<Remaining, State>,
        reps: &[usize],
    ) -> Result<(usize, usize), String> {
        let mut best = None;
        for &pivot in reps {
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
    /// counts solved orders including matching leaves. Checked
    /// references to equivalent orders cost no additional solve.
    /// Unsupported blocks and exhausted budgets return None, never estimates.
    pub fn internal(
        &self,
        set: &Optima<'_>,
        block: usize,
        budget: usize,
    ) -> Result<Option<InternalInterview>, String> {
        Self::solve_internal(set, block, budget, |_| false)
    }

    /// As `internal`, but solve disconnected residuals above height three
    /// one component at a time. Both products and their new factors count
    /// toward the budget, so this can cost more on small or symmetric orders.
    pub fn factored(
        &self,
        set: &Optima<'_>,
        block: usize,
        budget: usize,
    ) -> Result<Option<InternalInterview>, String> {
        Self::solve_internal(set, block, budget, |_| true)
    }

    /// Choose joint or factored search once from the block's comparisons.
    /// No trial solves or retries. Either choice uses the same exact checker.
    pub fn automatic(
        &self,
        set: &Optima<'_>,
        block: usize,
        budget: usize,
    ) -> Result<Option<InternalInterview>, String> {
        Self::solve_internal(set, block, budget, Graph::prefer_factors)
    }

    fn solve_internal(
        set: &Optima<'_>,
        block: usize,
        budget: usize,
        select: fn(&Graph) -> bool,
    ) -> Result<Option<InternalInterview>, String> {
        let Some(graph) = Graph::binary(set, block)? else {
            return Ok(None);
        };
        if budget == 0 {
            return Ok(None);
        }
        let factor = select(&graph);
        let mut states = BTreeMap::new();
        let mut index = Index::default();
        // Explicit postorder, one child at a time. A frame resumes at
        // the next (pivot,answer); keys shrink strictly along the stack.
        enum Work {
            Visit(Remaining),
            Join(Remaining, Vec<Remaining>),
            Resume(Remaining, usize, Vec<usize>),
        }
        let mut stack = vec![Work::Visit(graph.all())];
        'visit: while let Some(work) = stack.pop() {
            let (key, mut cursor, saved) = match work {
                Work::Visit(key) => {
                    if states.contains_key(&key) {
                        continue;
                    }
                    (key, 0, None)
                }
                Work::Resume(key, cursor, reps) => (key, cursor, Some(reps)),
                Work::Join(key, parts) => {
                    let depth = factors::depth(&parts, &states)?;
                    states.insert(key, State::Product { parts, depth });
                    continue;
                }
            };
            let g = graph.restrict(&key);
            if cursor == 0 {
                if let Some(t) = index.lookup(&graph, &g, &key, &states)? {
                    states.insert(key, State::Reuse(t));
                    continue;
                }
                if index.len() > budget {
                    return Ok(None);
                }
                if factor
                    && !g.short()
                    && let Some(parts) = g.factors(&key)
                {
                    let children = parts
                        .iter()
                        .rev()
                        .cloned()
                        .map(Work::Visit)
                        .collect::<Vec<_>>();
                    stack.push(Work::Join(key, parts));
                    stack.extend(children);
                    continue;
                }
            }
            let state = if g.short() {
                let plan = g.compile();
                plan.check()?;
                State::Finish(plan)
            } else {
                let reps = saved.unwrap_or_else(|| g.representatives());
                while cursor / 2 < reps.len() {
                    let pivot = reps[cursor / 2];
                    let high = cursor % 2 == 1;
                    cursor += 1;
                    let child = g.residual(&key, pivot, high);
                    if !states.contains_key(&child) {
                        stack.push(Work::Resume(key, cursor, reps));
                        stack.push(Work::Visit(child));
                        continue 'visit;
                    }
                }
                let (depth, pivot) = g.best(&key, &states, &reps)?;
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
        self.states.len() - self.reused()
    }

    /// Solved orders whose certificate adds independent component depths.
    pub fn products(&self) -> usize {
        self.states
            .values()
            .filter(|s| matches!(s, State::Product { .. }))
            .count()
    }

    /// Distinct labeled residuals redirected to an already solved order.
    pub fn reused(&self) -> usize {
        self.states
            .values()
            .filter(|s| matches!(s, State::Reuse(_)))
            .count()
    }

    /// Internal output indices grouped by equivalent worst-case cost.
    /// Order reversal can exchange low and high branch costs.
    /// The first member represents the group. Matching leaves need no split.
    pub fn pivot_groups(&self) -> Vec<Vec<usize>> {
        let mut groups = Vec::<Vec<usize>>::new();
        let mut indices = BTreeMap::new();
        let classes = self.graph.branch_classes();
        for (i, &(output, _)) in self.graph.outputs.iter().enumerate() {
            if self.graph.middle(i) {
                let slot = *indices.entry(classes[i]).or_insert_with(|| {
                    groups.push(Vec::new());
                    groups.len() - 1
                });
                groups[slot].push(output);
            }
        }
        groups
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
                State::Reuse(t) => t.check(&self.graph, &g, &self.states)?,
                State::Product { parts, depth } => {
                    g.check_partition(key, parts)?;
                    if factors::depth(parts, &self.states)? != *depth {
                        return Err("incorrect product depth".into());
                    }
                }
                State::Finish(p) if g.short() && g == p.graph => p.check()?,
                State::Ask { depth, pivot } if !g.short() => {
                    let reps = g.representatives();
                    g.check_coverage(&reps)?;
                    if g.best(key, &self.states, &reps)? != (*depth, *pivot) {
                        return Err("incorrect internal optimum".into());
                    }
                }
                _ => return Err("incorrect internal strategy".into()),
            }
        }
        Ok(())
    }

    pub fn next(&self, mut answers: &[i64]) -> Result<Option<(usize, [i64; 2])>, String> {
        // Each pending factor owns a local coordinate map. A reversal or
        // relabeling in one factor cannot change a sibling's answers.
        let mut work = vec![(self.graph.all(), self.graph.all(), false)];
        while let Some((key, actual, reversed)) = work.pop() {
            match &self.states[&key] {
                State::Reuse(t) => {
                    let mapped = t.image.iter().map(|&i| actual[i]).collect();
                    work.push((t.source.clone(), mapped, reversed ^ t.reversed));
                }
                State::Product { parts, .. } => {
                    for part in parts.iter().rev() {
                        let mapped = part
                            .iter()
                            .map(|i| actual[key.binary_search(i).expect("checked factor")])
                            .collect();
                        work.push((part.clone(), mapped, reversed));
                    }
                }
                State::Finish(p) => {
                    if let Some(next) =
                        p.replay(&mut answers, reversed, |i| self.graph.outputs[actual[i]])?
                    {
                        return Ok(Some(next));
                    }
                }
                State::Ask { pivot, .. } => {
                    let (i, low) = self.graph.outputs[actual[*pivot]];
                    let Some((&v, rest)) = answers.split_first() else {
                        return Ok(Some((i, [low, low + 1])));
                    };
                    if v != low && v != low + 1 {
                        return Err("answer outside binary window".into());
                    }
                    let g = self.graph.restrict(&key);
                    let kept = g.residual(&g.all(), *pivot, (v != low) ^ reversed);
                    work.push((
                        kept.iter().map(|&i| key[i]).collect(),
                        kept.iter().map(|&i| actual[i]).collect(),
                        reversed,
                    ));
                    answers = rest;
                }
            }
        }
        if !answers.is_empty() {
            return Err("extra answer".into());
        }
        Ok(None)
    }
}

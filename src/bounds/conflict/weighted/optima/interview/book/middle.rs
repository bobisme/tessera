//! Height at most three. Match outer vertices across length-two paths.
//! A middle answer saves at least one endpoint per matched pair.
use super::{Choice, Optima, Orders, QuestionBook};
use std::collections::{BTreeSet, VecDeque};
mod internal;
pub use internal::InternalInterview;

#[cfg(test)]
#[test]
fn reject_reused_endpoints_and_bad_witness() {
    let mut plan = Graph {
        outputs: (0..5).map(|i| (i, 0)).collect(),
        before: vec![vec![], vec![], vec![0, 1], vec![2], vec![2]],
        after: vec![vec![2], vec![2], vec![3, 4], vec![], vec![]],
    }
    .compile();
    plan.check().unwrap();
    let original = plan.paths[1];
    plan.paths[1] = plan.paths[0];
    assert!(plan.check().is_err());
    plan.paths[1] = original;
    plan.high.fill(false);
    assert!(plan.check().is_err());
    plan.high[2] = true;
    assert!(plan.check().is_err());
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Graph {
    outputs: Vec<(usize, i64)>,
    before: Vec<Vec<usize>>,
    after: Vec<Vec<usize>>,
}

#[derive(Debug, Clone)]
pub struct MiddleInterview {
    graph: Graph,
    // Local indices. Middles may repeat, endpoints must be disjoint.
    paths: Vec<[usize; 3]>,
    high: Vec<bool>,
}

impl Graph {
    fn extract(set: &Optima<'_>, block: usize) -> Result<Option<Self>, String> {
        Ok(Self::binary(set, block)?.filter(Self::short))
    }

    fn binary(set: &Optima<'_>, block: usize) -> Result<Option<Self>, String> {
        let blocks = set.blocks();
        let info = &blocks.get(block).ok_or("unknown decision block")?.info;
        let o = Orders::new(set);
        let mut vertices = BTreeSet::new();
        for &c in &info.choices {
            let Choice::Output(i) = c else {
                return Ok(None);
            };
            if !o.binary[i + 1] {
                return Ok(None);
            }
            vertices.insert(o.component[i + 1]);
        }
        let n = vertices.len();
        if n != info.spanning.len() {
            return Ok(None);
        }
        let mut local = vec![None; o.component.len()];
        let mut outputs = Vec::with_capacity(n);
        for (i, &v) in vertices.iter().enumerate() {
            local[v] = Some(i);
            outputs.push((
                v - 1,
                i64::try_from(o.minimum[v]).map_err(|_| "invalid endpoint")?,
            ));
        }
        let mut before = vec![vec![]; n];
        let mut after = vec![vec![]; n];
        for (i, &v) in vertices.iter().enumerate() {
            for &w in &o.successors[v] {
                let Some(j) = local[w] else { return Ok(None) };
                after[i].push(j);
            }
            after[i].sort_unstable();
            after[i].dedup();
            for &j in &after[i] {
                before[j].push(i);
            }
        }
        Ok(Some(Self {
            outputs,
            before,
            after,
        }))
    }

    fn short(&self) -> bool {
        // Any longer chain contains two consecutive internal vertices.
        !(0..self.outputs.len())
            .any(|i| self.middle(i) && self.after[i].iter().any(|&j| self.middle(j)))
    }

    fn middle(&self, i: usize) -> bool {
        !self.before[i].is_empty() && !self.after[i].is_empty()
    }

    fn compile(self) -> MiddleInterview {
        let n = self.outputs.len();
        // The bipartite graph can be quadratic even for a single middle
        // hub. Keep it factored: visit each middle's list once per BFS.
        let mut mate = vec![None; n];
        let mut via = vec![0; n];
        // Seed with a maximal matching, using each hub's two lists once.
        for m in (0..n).filter(|&i| self.middle(i)) {
            let mut upper = self.after[m].iter();
            for &a in &self.before[m] {
                if mate[a].is_some() {
                    continue;
                }
                let Some(&b) = upper.find(|&&j| mate[j].is_none()) else {
                    break;
                };
                mate[a] = Some(b);
                mate[b] = Some(a);
                via[a] = m;
            }
        }
        let mut reached = vec![false; n];
        let mut parent = vec![0; n];
        'augment: loop {
            reached.fill(false);
            let mut queue = VecDeque::new();
            for i in 0..n {
                if self.before[i].is_empty() && mate[i].is_none() {
                    reached[i] = true;
                    queue.push_back(i);
                }
            }
            while let Some(a) = queue.pop_front() {
                for &m in &self.after[a] {
                    if !self.middle(m) || reached[m] {
                        continue;
                    }
                    reached[m] = true;
                    parent[m] = a;
                    for &b in &self.after[m] {
                        if reached[b] {
                            continue;
                        }
                        reached[b] = true;
                        parent[b] = m;
                        if let Some(next) = mate[b] {
                            if !reached[next] {
                                reached[next] = true;
                                queue.push_back(next);
                            }
                        } else {
                            let mut end = b;
                            loop {
                                let mid = parent[end];
                                let start = parent[mid];
                                let old = mate[start].replace(end);
                                mate[end] = Some(start);
                                via[start] = mid;
                                let Some(prev) = old else { continue 'augment };
                                end = prev;
                            }
                        }
                    }
                }
            }
            break;
        }
        // Unmatched lowers and alternating paths determine a minimum
        // cover. Put reachable middles high; all others low.
        let paths = (0..n)
            .filter(|&i| self.before[i].is_empty())
            .filter_map(|i| mate[i].map(|b| [i, via[i], b]))
            .collect();
        let high = (0..n)
            .map(|i| !self.before[i].is_empty() && (self.after[i].is_empty() || reached[i]))
            .collect();
        MiddleInterview {
            graph: self,
            paths,
            high,
        }
    }
}

impl QuestionBook {
    /// Exact output-only binary interviews with at most three vertices
    /// in any chain. No shared representative or bit-mask cap required.
    pub fn middle_first(
        &self,
        set: &Optima<'_>,
        block: usize,
    ) -> Result<Option<MiddleInterview>, String> {
        let Some(graph) = Graph::extract(set, block)? else {
            return Ok(None);
        };
        let plan = graph.compile();
        plan.check()?;
        Ok(Some(plan))
    }
}

impl MiddleInterview {
    pub fn depth(&self) -> usize {
        self.graph.outputs.len() - self.paths.len()
    }
    /// Matched (lower, middle, upper) representative output indices.
    pub fn paths(&self) -> impl Iterator<Item = [usize; 3]> + '_ {
        self.paths
            .iter()
            .map(|p| p.map(|i| self.graph.outputs[i].0))
    }
    pub fn witness(&self) -> impl Iterator<Item = (usize, i64)> + '_ {
        self.graph
            .outputs
            .iter()
            .zip(&self.high)
            .map(|(&(i, low), &high)| (i, low + i64::from(high)))
    }
    pub fn verify(&self, set: &Optima<'_>, block: usize) -> Result<(), String> {
        if Graph::extract(set, block)?.as_ref() != Some(&self.graph) {
            return Err("different decision block".into());
        }
        self.check()
    }
    fn check(&self) -> Result<(), String> {
        let g = &self.graph;
        let n = g.outputs.len();
        let mut used = vec![false; n];
        for &[a, m, b] in &self.paths {
            if a >= n
                || m >= n
                || b >= n
                || used[a]
                || used[b]
                || g.after[a].binary_search(&m).is_err()
                || g.after[m].binary_search(&b).is_err()
            {
                return Err("invalid savings path".into());
            }
            used[a] = true;
            used[b] = true;
        }
        // Check the actual schedule, independently of the matching.
        if self.high.len() != n {
            return Err("wrong schedule size".into());
        }
        let mut free = vec![true; n];
        for i in 0..n {
            for &j in &g.after[i] {
                match (self.high[i], self.high[j]) {
                    (true, false) => return Err("infeasible witness".into()),
                    (true, true) => free[j] = false,
                    (false, false) => free[i] = false,
                    _ => (),
                }
            }
        }
        if free.iter().filter(|&&x| x).count() != self.depth() {
            return Err("unmatched lower bound".into());
        }
        Ok(())
    }

    /// Ask internal components, then remaining minima and maxima.
    pub fn next(&self, mut answers: &[i64]) -> Result<Option<(usize, [i64; 2])>, String> {
        let next = self.replay(&mut answers, false, |i| self.graph.outputs[i])?;
        if !answers.is_empty() {
            return Err("extra answer".into());
        }
        Ok(next)
    }

    fn replay(
        &self,
        answers: &mut &[i64],
        reversed: bool,
        coordinate: impl Fn(usize) -> (usize, i64),
    ) -> Result<Option<(usize, [i64; 2])>, String> {
        let g = &self.graph;
        let n = g.outputs.len();
        let mut skip = vec![false; n];
        let order = (0..n)
            .filter(|&i| g.middle(i))
            .chain((0..n).filter(|&i| g.before[i].is_empty()))
            .chain((0..n).filter(|&i| g.after[i].is_empty() && !g.before[i].is_empty()));
        for i in order {
            if skip[i] {
                continue;
            }
            let (output, low) = coordinate(i);
            let Some((&v, rest)) = answers.split_first() else {
                return Ok(Some((output, [low, low + 1])));
            };
            *answers = rest;
            if v != low && v != low + 1 {
                return Err("answer outside binary window".into());
            }
            let fixed = if (v == low) ^ reversed {
                &g.before[i]
            } else {
                &g.after[i]
            };
            for &j in fixed {
                skip[j] = true;
            }
        }
        Ok(None)
    }
}

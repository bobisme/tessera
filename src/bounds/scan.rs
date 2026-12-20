use super::{Answer, BoundsProgram, Difference, Slot::*};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Band(i128, i128);

impl Band {
    fn reverse(self) -> Self {
        Self(-self.1, -self.0)
    }
    fn intersect(&mut self, b: Self) {
        self.0 = self.0.max(b.0);
        self.1 = self.1.min(b.1);
    }
    fn shift(self, b: Self) -> Self {
        Self(self.0 + b.0, self.1 + b.1)
    }
}

impl From<(i64, i64)> for Band {
    fn from((lo, hi): (i64, i64)) -> Self {
        Self(lo.into(), hi.into())
    }
}

#[derive(Debug, Clone, Copy)]
struct Link(usize, usize, Band);

// Each local band starts inside i64. Nonempty intersections stay there.
// Step endpoints can have magnitude 2^63 after reversing a difference.
fn propagate(
    ranges: &mut [Band],
    links: impl DoubleEndedIterator<Item = Link> + ExactSizeIterator + Clone,
    chords: &[Link],
) -> bool {
    // After round r, every path using <= r chords has propagated.
    // With a feasible assignment every directed cycle has nonnegative
    // weight, so a tightest bound uses a simple path (at most k chords).
    // A spanning tree has exactly one fewer link than vertices.
    let limit = chords.len().min(links.len());
    for _ in 0..=limit {
        for Link(a, b, step) in links.clone() {
            let reach = ranges[a].shift(step);
            ranges[b].intersect(reach);
            if step.0 > step.1 || ranges[b].0 > ranges[b].1 {
                return false;
            }
        }
        for Link(a, b, step) in links.clone().rev() {
            let reach = ranges[b].shift(step.reverse());
            ranges[a].intersect(reach);
        }
        let mut changed = false;
        for &Link(a, b, s) in chords {
            let (u, v) = (ranges[a], ranges[b]);
            ranges[b].intersect(u.shift(s));
            ranges[a].intersect(v.shift(s.reverse()));
            if s.0 > s.1 || ranges[a].0 > ranges[a].1 || ranges[b].0 > ranges[b].1 {
                return false;
            }
            changed |= u != ranges[a] || v != ranges[b];
        }
        if !changed {
            return true;
        }
    }
    false
}

fn answer(ranges: Vec<Band>) -> Answer {
    let (lower, upper) = ranges
        .into_iter()
        .map(|Band(lo, hi)| {
            debug_assert!(lo <= hi);
            (i64::try_from(lo).unwrap(), i64::try_from(hi).unwrap())
        })
        .unzip();
    Answer::extrema(lower, upper)
}

/// Solve arbitrary-length arrays. `windows[i]` bounds output i and
/// `steps[i]` bounds output i+1 minus output i. Both ends are inclusive.
pub fn scan(windows: &[(i64, i64)], steps: &[(i64, i64)]) -> Result<Answer, String> {
    if steps.len() != windows.len().saturating_sub(1) {
        return Err("expected one step per adjacent pair".into());
    }
    let mut ranges: Vec<_> = windows.iter().copied().map(Band::from).collect();
    if ranges.iter().any(|b| b.0 > b.1)
        || !propagate(
            &mut ranges,
            steps
                .iter()
                .enumerate()
                .map(|(i, &step)| Link(i, i + 1, step.into())),
            &[],
        )
    {
        return Ok(Answer::Impossible);
    }
    Ok(answer(ranges))
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Strategy {
    Scan,
    Tree,
    Cyclic { chords: usize },
    Closure,
}

#[derive(Debug)]
enum Plan {
    Scan {
        strategy: Strategy,
        outputs: usize,
        forest: Forest,
        rules: Vec<Difference>,
    },
    Closure(BoundsProgram),
}

/// Recognize a spanning forest in the output graph before building a
/// dense matrix. Fixed inputs impose local bounds, never graph edges.
#[derive(Debug)]
pub struct BoundsPlan {
    inputs: usize,
    plan: Plan,
}

impl BoundsPlan {
    pub(super) fn source(&self) -> (usize, usize, &[Difference]) {
        match &self.plan {
            Plan::Scan { outputs, rules, .. } => (self.inputs, *outputs, rules),
            Plan::Closure(p) => (self.inputs, p.lower.len(), &p.rules),
        }
    }

    pub fn compile(inputs: usize, outputs: usize, rules: &[Difference]) -> Result<Self, String> {
        if outputs == 0 {
            return Err("expected at least one output".into());
        }
        for rule in rules {
            for slot in [rule.from, rule.to] {
                if match slot {
                    Input(i) => i >= inputs,
                    Output(i) => i >= outputs,
                } {
                    return Err(format!("unknown slot {slot:?}"));
                }
            }
        }
        let (strategy, forest) = forest(outputs, rules)?;
        // Use the matrix only when the graph already occupies quadratic
        // space and repeated sweeps can also take cubic time per query.
        let slots = inputs.saturating_add(outputs).saturating_add(1);
        let k = forest.chords.len();
        let plan = if k >= slots && k >= slots.saturating_mul(slots) / 4 {
            Plan::Closure(BoundsProgram::compile(inputs, outputs, rules)?)
        } else {
            Plan::Scan {
                strategy,
                outputs,
                forest,
                rules: rules.to_vec(),
            }
        };
        Ok(Self { inputs, plan })
    }

    pub fn strategy(&self) -> Strategy {
        match self.plan {
            Plan::Scan { strategy, .. } => strategy,
            Plan::Closure(_) => Strategy::Closure,
        }
    }

    pub fn run(&self, x: &[i64]) -> Result<Answer, String> {
        if self.inputs != x.len() {
            return Err("wrong input length".into());
        }
        match &self.plan {
            Plan::Closure(p) => p.run(x),
            Plan::Scan {
                strategy: _,
                outputs,
                forest,
                rules,
            } => {
                let mut ranges = vec![Band::from((i64::MIN, i64::MAX)); *outputs];
                for r in rules {
                    let step = Band::from((r.min, r.max));
                    let (input, out, delta) = match (r.from, r.to) {
                        (Input(i), Output(j)) => (i, j, step),
                        (Output(j), Input(i)) => (i, j, step.reverse()),
                        (Input(i), Input(j)) => {
                            let diff = i128::from(x[j]) - i128::from(x[i]);
                            if !(step.0..=step.1).contains(&diff) {
                                return Ok(Answer::Impossible);
                            }
                            continue;
                        }
                        (Output(a), Output(b)) => {
                            if a == b && !(step.0..=step.1).contains(&0) {
                                return Ok(Answer::Impossible);
                            }
                            continue;
                        }
                    };
                    let v = i128::from(x[input]);
                    ranges[out].intersect(delta.shift(Band(v, v)));
                }
                if ranges.iter().any(|b| b.0 > b.1) {
                    return Ok(Answer::Impossible);
                }
                let (mut start, mut first) = (0, 0);
                for &(end, last) in &forest.ends {
                    if !propagate(
                        &mut ranges,
                        forest.links[start..end].iter().copied(),
                        &forest.chords[first..last],
                    ) {
                        return Ok(Answer::Impossible);
                    }
                    (start, first) = (end, last);
                }
                let answer = answer(ranges);
                let valid = |y: &[i64]| BoundsProgram::accepts(rules, x, y);
                let checked = match &answer {
                    Answer::Impossible => true,
                    Answer::Unique(y) => valid(y),
                    Answer::Ambiguous { lower, upper, .. } => valid(lower) && valid(upper),
                };
                if !checked {
                    return Err("scan violated original constraints".into());
                }
                Ok(answer)
            }
        }
    }
}

#[derive(Debug)]
struct Forest {
    links: Vec<Link>,
    chords: Vec<Link>,
    // Exclusive ends in both flat arrays, one pair per nontrivial component.
    ends: Vec<(usize, usize)>,
}

// Discover parents iteratively. Reverse discovery order eliminates leaves
// first, so the existing sweep sees every child's final message before its
// parent sends one. The reverse pass then distributes the root constraints.
fn forest(outputs: usize, rules: &[Difference]) -> Result<(Strategy, Forest), String> {
    let mut neighbors = Vec::new();
    neighbors
        .try_reserve_exact(outputs)
        .map_err(|_| "too many outputs")?;
    neighbors.resize_with(outputs, Vec::<(usize, Band)>::new);
    for rule in rules {
        let (Output(a), Output(b)) = (rule.from, rule.to) else {
            continue;
        };
        if a == b {
            continue;
        }
        let step = Band::from((rule.min, rule.max));
        neighbors[a].push((b, step));
        neighbors[b].push((a, step.reverse()));
    }
    let mut strategy = Strategy::Scan;
    let mut links = vec![];
    let mut chords: Vec<Link> = vec![];
    let mut ends = vec![];
    let mut last_chord = vec![None::<usize>; outputs];
    let mut parent = vec![None; outputs];
    let mut incoming = vec![None; outputs];
    let mut stack = vec![];
    for start in 0..outputs {
        if parent[start].is_some() {
            continue;
        }
        parent[start] = Some(start);
        let begin = links.len();
        stack.push(start);
        while let Some(i) = stack.pop() {
            let mut degree = usize::from(i != start);
            for &(j, s) in &neighbors[i] {
                if parent[i] == Some(j) {
                    continue;
                }
                match parent[j] {
                    None => {
                        parent[j] = Some(i);
                        incoming[j] = Some(links.len());
                        links.push(Link(j, i, s.reverse()));
                        stack.push(j);
                        degree += 1;
                    }
                    // Parallel edges: index the existing link in constant
                    // time even for a star with many repeated constraints.
                    Some(p) if p == i => {
                        let index = incoming[j].expect("non-root has an incoming edge");
                        links[index].2.intersect(s.reverse());
                    }
                    // Process each non-tree pair only at its lower index.
                    // All rules at i are contiguous, so one slot per j
                    // suffices to intersect duplicates in constant time.
                    Some(_) if i < j => {
                        if let Some(k) = last_chord[j]
                            && chords[k].0 == i
                        {
                            chords[k].2.intersect(s);
                        } else {
                            last_chord[j] = Some(chords.len());
                            chords.push(Link(i, j, s));
                        }
                    }
                    Some(_) => {}
                }
            }
            if degree > 2 {
                strategy = Strategy::Tree;
            }
        }
        if links.len() > begin {
            links[begin..].reverse();
            ends.push((links.len(), chords.len()));
        }
    }
    if !chords.is_empty() {
        strategy = Strategy::Cyclic {
            chords: chords.len(),
        };
    }
    Ok((
        strategy,
        Forest {
            links,
            chords,
            ends,
        },
    ))
}

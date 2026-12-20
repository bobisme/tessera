use super::{Answer, BoundsProgram, Difference, Slot::*};

#[derive(Clone, Copy, Debug)]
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
fn sweep(mut ranges: Vec<Band>, links: impl DoubleEndedIterator<Item = Link> + Clone) -> Answer {
    if ranges.iter().any(|r| r.0 > r.1) {
        return Answer::Impossible;
    }
    for Link(a, b, step) in links.clone() {
        let reach = ranges[a].shift(step);
        ranges[b].intersect(reach);
        if step.0 > step.1 || ranges[b].0 > ranges[b].1 {
            return Answer::Impossible;
        }
    }
    for Link(a, b, step) in links.rev() {
        let reach = ranges[b].shift(step.reverse());
        ranges[a].intersect(reach);
    }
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
    Ok(sweep(
        windows.iter().copied().map(Band::from).collect(),
        steps
            .iter()
            .enumerate()
            .map(|(i, &step)| Link(i, i + 1, step.into())),
    ))
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Strategy {
    Scan,
    Tree,
    Closure,
}

#[derive(Debug)]
enum Plan {
    Scan {
        strategy: Strategy,
        outputs: usize,
        links: Vec<Link>,
        rules: Vec<Difference>,
    },
    Closure(BoundsProgram),
}

/// Recognize forest components in the output graph before building a
/// dense matrix. Fixed inputs impose local bounds, never graph edges.
#[derive(Debug)]
pub struct BoundsPlan {
    inputs: usize,
    plan: Plan,
}

impl BoundsPlan {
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
        let plan = match forest(outputs, rules)? {
            Some((strategy, links)) => Plan::Scan {
                strategy,
                outputs,
                links,
                rules: rules.to_vec(),
            },
            None => Plan::Closure(BoundsProgram::compile(inputs, outputs, rules)?),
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
                links,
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
                let answer = sweep(ranges, links.iter().copied());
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

// Discover parents iteratively. Reverse discovery order eliminates leaves
// first, so the existing sweep sees every child's final message before its
// parent sends one. The reverse pass then distributes the root constraints.
fn forest(outputs: usize, rules: &[Difference]) -> Result<Option<(Strategy, Vec<Link>)>, String> {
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
    let mut parent = vec![None; outputs];
    let mut incoming = vec![None; outputs];
    let mut stack = vec![];
    for start in 0..outputs {
        if parent[start].is_some() {
            continue;
        }
        parent[start] = Some(start);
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
                    Some(_) => return Ok(None),
                }
            }
            if degree > 2 {
                strategy = Strategy::Tree;
            }
        }
    }
    links.reverse();
    Ok(Some((strategy, links)))
}

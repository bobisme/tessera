//! Remove forced offsets, then separate independent sets of choices.
use super::{Choice, Optima};
use std::collections::{BTreeMap, BTreeSet};
mod book;
pub use book::{
    AlternatingInterview, Boundary, CutChallenge, CutFormula, InternalInterview, LayerInterview,
    MiddleInterview, QuestionBook, QuestionTree, Replay, Separator, WidthInterview,
};

#[derive(Debug, Clone)]
pub struct DecisionBlock {
    /// Nonconstant coordinates. Different blocks can be answered independently.
    pub choices: Vec<Choice>,
    /// A sufficient fixed list, preferring edits to output questions.
    pub spanning: Vec<Choice>,
    /// Recommended first question for this block.
    pub first: Choice,
    /// Bounds on the best worst-case number of adaptive questions.
    pub lower: usize,
    pub upper: usize,
}

#[derive(Debug, Clone)]
pub struct Interview {
    pub blocks: Vec<DecisionBlock>,
    pub branches_examined: usize,
}

impl Interview {
    pub fn next_question(&self) -> Option<Choice> {
        self.blocks.first().map(|b| b.first)
    }
    pub fn bounds(&self) -> (usize, usize) {
        self.blocks
            .iter()
            .fold((0, 0), |(l, h), b| (l + b.lower, h + b.upper))
    }
}

struct Union(Vec<usize>);
impl Union {
    fn root(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }
    fn join(&mut self, a: usize, b: usize) -> bool {
        let a = self.root(a);
        let b = self.root(b);
        self.0[a] = b;
        a != b
    }
}

// A tight directed path forces a one-sided relation between shifts.
// Mutual reachability forces equal shifts in every remaining optimum.
fn components(set: &Optima<'_>) -> Vec<usize> {
    let y = set.values();
    let n = y.len();
    let mut out = vec![vec![]; n];
    let mut back = vec![vec![]; n];
    for e in &set.edges {
        if y[e.to] - y[e.from] == e.weight {
            out[e.from].push(e.to);
            back[e.to].push(e.from);
        }
    }
    // Iterative Kosaraju: long chains must not consume the call stack.
    let mut seen = vec![false; n];
    let mut order = vec![];
    let mut stack = vec![];
    for start in 0..n {
        stack.push((start, false));
        while let Some((i, exit)) = stack.pop() {
            if exit {
                order.push(i);
            } else if !seen[i] {
                seen[i] = true;
                stack.push((i, true));
                stack.extend(out[i].iter().map(|&j| (j, false)));
            }
        }
    }
    let mut id = vec![usize::MAX; n];
    let mut todo = vec![];
    for i in order.into_iter().rev() {
        if id[i] != usize::MAX {
            continue;
        }
        todo.push(i);
        while let Some(j) = todo.pop() {
            if id[j] != usize::MAX {
                continue;
            }
            id[j] = i;
            todo.extend(&back[j]);
        }
    }
    id
}

struct Block {
    info: DecisionBlock,
    candidates: Vec<Choice>,
}

impl Optima<'_> {
    /// Emit an instance proof obligation: two remaining optima agreeing
    /// on these coordinates agree everywhere. Lean must check the result.
    pub fn lean_questions(&self, questions: &[Choice]) -> Result<String, String> {
        for &q in questions {
            self.coordinate(q)?;
        }
        let mut text = self.lean()?;
        let name = |q: Choice| match q {
            Choice::Output(i) => format!("y{i}"),
            Choice::Change(i) => format!("d{i}"),
        };
        let all: Vec<_> = (0..self.policy.len())
            .map(Choice::Change)
            .chain((0..self.plan.source().1).map(Choice::Output))
            .collect();
        let left = all.iter().copied().map(name).collect::<Vec<_>>().join(" ");
        let right = all
            .iter()
            .map(|&q| format!("{}'", name(q)))
            .collect::<Vec<_>>()
            .join(" ");
        let agree = |qs: &[Choice]| {
            qs.iter()
                .map(|&q| {
                    let v = name(q);
                    format!("{v} = {v}'")
                })
                .collect::<Vec<_>>()
                .join(" ∧ ")
        };
        let premise = if questions.is_empty() {
            String::new()
        } else {
            format!("(_same : {})", agree(questions))
        };
        let conclusion = agree(&all);
        text.push_str(&format!(
            "
namespace WeightedRepair
set_option maxHeartbeats 4000000
theorem sufficient ({left} {right} : Int)
    (_a : remaining {left}) (_b : remaining {right}) {premise} :
    {conclusion} := by
  unfold remaining at _a _b
  omega
#print axioms sufficient
end WeightedRepair
"
        ));
        Ok(text)
    }

    fn blocks(&self) -> Vec<Block> {
        let id = components(self);
        let fixed = id[0];
        let mut connected = Union((0..id.len()).collect());
        // A link implied by the individual windows cannot couple choices.
        // Drop these links even if they join two otherwise separate groups.
        let y = self.values();
        let up = self.distances(&y, 0, false);
        let down = self.distances(&y, 0, true);
        for e in &self.edges {
            let (a, b) = (id[e.from], id[e.to]);
            if a != fixed && b != fixed && up[e.to] + down[e.from] > e.weight + y[e.from] - y[e.to]
            {
                connected.join(a, b);
            }
        }
        // An editable difference can observe two otherwise independent
        // outputs. Keep its endpoints together for additive query costs.
        for j in 0..self.policy.len() {
            let (u, v, _) = self.coordinate(Choice::Change(j)).expect("known allowance");
            if id[u] != fixed && id[v] != fixed {
                connected.join(id[u], id[v]);
            }
        }
        let mut blocks = Vec::<Block>::new();
        let mut index = BTreeMap::new();
        let mut pairs = BTreeSet::new();
        let mut tree = Union((0..id.len()).collect());
        for c in (0..self.policy.len())
            .map(Choice::Change)
            .chain((0..id.len() - 1).map(Choice::Output))
        {
            let (u, v, _) = self.coordinate(c).expect("known coordinate");
            let (a, b) = (id[u], id[v]);
            if a == b {
                continue;
            }
            let root = connected.root(if a == fixed { b } else { a });
            let k = *index.entry(root).or_insert_with(|| {
                blocks.push(Block {
                    info: DecisionBlock {
                        choices: vec![],
                        spanning: vec![],
                        first: c,
                        lower: 0,
                        upper: 0,
                    },
                    candidates: vec![],
                });
                blocks.len() - 1
            });
            let block = &mut blocks[k];
            block.info.choices.push(c);
            // Same endpoints give the same partition, up to sign and offset.
            if pairs.insert((a.min(b), a.max(b))) {
                block.candidates.push(c);
            }
            if tree.join(a, b) {
                block.info.spanning.push(c);
            }
        }
        for b in &mut blocks {
            b.info.upper = b.info.spanning.len();
            // Prefixes of a topological order of the tight DAG give
            // upper+1 distinct unit shifts. Each difference takes at
            // most two values along that chain.
            b.info.lower = b.info.upper.ilog2() as usize + 1;
        }
        blocks
    }

    /// Budget counts conditional branches, not schedules. With zero budget
    /// the graph alone supplies a sufficient list and a lower bound.
    /// After `select`, call again on the restricted set.
    pub fn interview(&self, budget: usize) -> Result<Interview, String> {
        let mut left = budget;
        let mut blocks = vec![];
        for b in self.blocks() {
            blocks.push(self.optimize_block(b, &mut left, 0)?);
        }
        Ok(Interview {
            blocks,
            branches_examined: budget - left,
        })
    }

    fn optimize_block(
        &self,
        b: Block,
        left: &mut usize,
        depth: usize,
    ) -> Result<DecisionBlock, String> {
        let mut info = b.info;
        if info.lower == info.upper || *left == 0 || depth >= 64 {
            return Ok(info);
        }
        let members: BTreeSet<_> = info
            .choices
            .iter()
            .filter_map(|c| match c {
                Choice::Output(i) => Some(*i),
                _ => None,
            })
            .collect();
        let mut lower = info.upper;
        for c in b.candidates {
            if info.upper == info.lower {
                break;
            }
            if *left == 0 {
                lower = info.lower;
                break;
            }
            let r = self.range(c)?;
            if r.end() - r.start() >= *left as i128 {
                lower = info.lower;
                continue;
            }
            let (mut lo, mut hi) = (1, 1);
            for answer in r {
                if *left == 0 {
                    hi = info.upper;
                    break;
                }
                *left -= 1;
                let branch = self.select(c, answer)?;
                let mut sums = (1, 1);
                for child in branch.blocks() {
                    // Equalities inside one block can split it, never
                    // connect it to a different block.
                    if !child
                        .info
                        .choices
                        .iter()
                        .any(|q| matches!(q,Choice::Output(i) if members.contains(i)))
                    {
                        continue;
                    }
                    let part = branch.optimize_block(child, left, depth + 1)?;
                    sums.0 += part.lower;
                    sums.1 += part.upper;
                }
                lo = lo.max(sums.0);
                hi = hi.max(sums.1);
                if lo >= info.upper {
                    break;
                }
            }
            lower = lower.min(lo);
            if hi < info.upper {
                info.upper = hi;
                info.first = c;
            }
        }
        info.lower = info.lower.max(lower).min(info.upper);
        Ok(info)
    }
}

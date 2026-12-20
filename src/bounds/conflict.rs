//! A directed cycle of upper bounds whose sum is strictly negative.
//! The checker needs only the original problem and the selected sides.
use super::{BoundsPlan, Difference, Slot};
use std::fmt::Write;
mod repair;
pub use repair::Repair;
mod weighted;
pub use weighted::{
    Allowance, AlternatingInterview, Boundary, Choice, CutChallenge, CutFormula, DecisionBlock,
    InternalInterview, Interview, LayerInterview, MiddleInterview, Optima, QuestionBook,
    QuestionTree, Replay, Separator, WeightedRepair, WidthInterview,
};

/// Zero-based indices in the original rules or output array.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    Minimum(usize),
    Maximum(usize),
    I64Min(usize),
    I64Max(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub cycle: Vec<Limit>,
}

// Vertex zero is the constant 0. Substitute the actual input values
// before searching, retaining source indices for independent replay.
#[derive(Clone, Copy)]
struct Edge {
    from: usize,
    to: usize,
    weight: i128,
    source: Limit,
}

struct Problem<'a> {
    rules: &'a [Difference],
    outputs: usize,
    x: &'a [i64],
}

impl<'a> Problem<'a> {
    fn new(plan: &'a BoundsPlan, x: &'a [i64]) -> Result<Self, String> {
        let (inputs, outputs, rules) = plan.source();
        if x.len() != inputs {
            return Err("wrong input length".into());
        }
        Ok(Self { rules, outputs, x })
    }

    fn edge(&self, source: Limit) -> Option<Edge> {
        let slot = |s| match s {
            Slot::Input(i) => (0, i128::from(self.x[i])),
            Slot::Output(i) => (i + 1, 0),
        };
        let (from, to, weight) = match source {
            Limit::Minimum(i) | Limit::Maximum(i) => {
                let r = self.rules.get(i)?;
                let (a, u) = slot(r.from);
                let (b, v) = slot(r.to);
                match source {
                    Limit::Maximum(_) => (a, b, i128::from(r.max) + u - v),
                    _ => (b, a, -i128::from(r.min) + v - u),
                }
            }
            Limit::I64Min(i) if i < self.outputs => (i + 1, 0, -i128::from(i64::MIN)),
            Limit::I64Max(i) if i < self.outputs => (0, i + 1, i128::from(i64::MAX)),
            _ => return None,
        };
        Some(Edge {
            from,
            to,
            weight,
            source,
        })
    }

    fn edges(&self, indices: impl IntoIterator<Item = usize>) -> Result<Vec<Edge>, String> {
        let mut edges = vec![];
        for i in indices {
            for source in [Limit::Maximum(i), Limit::Minimum(i)] {
                edges.push(self.edge(source).ok_or("invalid rule index")?);
            }
        }
        for i in 0..self.outputs {
            for source in [Limit::I64Min(i), Limit::I64Max(i)] {
                edges.push(self.edge(source).unwrap());
            }
        }
        Ok(edges)
    }

    fn find(&self, indices: &[usize]) -> Result<Option<Conflict>, String> {
        let n = self.outputs + 1;
        let edges = self.edges(indices.iter().copied())?;
        match relax(n, &edges)? {
            Relaxation::Distances(_) => Ok(None),
            Relaxation::Cycle(ids) => {
                let conflict = Conflict {
                    cycle: ids.into_iter().map(|i| edges[i].source).collect(),
                };
                conflict.check(self)?;
                Ok(Some(conflict))
            }
        }
    }
}

enum Relaxation {
    Distances(Vec<i128>),
    Cycle(Vec<usize>),
}

// Keep edge indices: the optimization residual network may have
// several arcs derived from the same side of one source rule.
fn relax(n: usize, edges: &[Edge]) -> Result<Relaxation, String> {
    // Implicit super-source. Scan both directions so long chains in
    // either input order can propagate within one round.
    let mut d = vec![0i128; n];
    let mut pred = vec![None; n];
    let mut seen = vec![0usize; n];
    for _ in 0..n {
        let mut changed = false;
        for (id, e) in edges
            .iter()
            .enumerate()
            .chain(edges.iter().enumerate().rev())
        {
            let v = d[e.from]
                .checked_add(e.weight)
                .ok_or("diagnostic distance overflow")?;
            if v < d[e.to] {
                d[e.to] = v;
                pred[e.to] = Some(id);
                changed = true;
            }
        }
        if !changed {
            return Ok(Relaxation::Distances(d));
        }
        // Strict improvements make every cycle in the predecessor
        // graph negative. Check early instead of waiting n rounds.
        seen.fill(0);
        for start in 0..n {
            let mut v = start;
            while seen[v] == 0 {
                seen[v] = start + 1;
                let Some(e) = pred[v] else { break };
                v = edges[e].from;
            }
            if seen[v] != start + 1 || pred[v].is_none() {
                continue;
            }
            let first = v;
            let mut cycle = vec![];
            loop {
                let e = pred[v].unwrap();
                cycle.push(e);
                v = edges[e].from;
                if v == first {
                    break;
                }
            }
            cycle.reverse();
            return Ok(Relaxation::Cycle(cycle));
        }
    }
    Err("failed to extract a negative cycle".into())
}

impl BoundsPlan {
    /// Diagnose independently of the selected runtime strategy. This
    /// optional search uses linear space and at most V relaxation rounds.
    pub fn explain(&self, x: &[i64]) -> Result<Option<Conflict>, String> {
        let problem = Problem::new(self, x)?;
        problem.find(&(0..problem.rules.len()).collect::<Vec<_>>())
    }
}

impl Conflict {
    fn check(&self, p: &Problem<'_>) -> Result<i128, String> {
        let mut sum = 0i128;
        let mut start = None;
        let mut last = None;
        for &side in &self.cycle {
            let e = p.edge(side).ok_or("unknown bound")?;
            if last.is_some_and(|i| i != e.from) {
                return Err("disconnected bounds".into());
            }
            start.get_or_insert(e.from);
            last = Some(e.to);
            sum = sum
                .checked_add(e.weight)
                .ok_or("certificate sum overflow")?;
        }
        if start != last || sum >= 0 {
            return Err("expected a closed, negative cycle".into());
        }
        Ok(sum)
    }

    /// Rebuild each inequality, check cancellation and return the
    /// negative right-hand side of `0 ≤ sum`. No solver invocation.
    pub fn verify(&self, plan: &BoundsPlan, x: &[i64]) -> Result<i128, String> {
        self.check(&Problem::new(plan, x)?)
    }

    pub fn rule_indices(&self) -> Vec<usize> {
        let mut ids: Vec<_> = self
            .cycle
            .iter()
            .filter_map(|side| match *side {
                Limit::Minimum(i) | Limit::Maximum(i) => Some(i),
                _ => None,
            })
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// Optional deletion pass. Each retained rule is necessary for this
    /// subset with inputs and integer limits fixed. Other cores can exist.
    pub fn irreducible(&self, plan: &BoundsPlan, x: &[i64]) -> Result<Self, String> {
        let p = Problem::new(plan, x)?;
        self.check(&p)?;
        let mut core = self.clone();
        let mut ids = core.rule_indices();
        for i in ids.clone() {
            if !ids.contains(&i) {
                continue;
            }
            let trial: Vec<_> = ids.iter().copied().filter(|&j| j != i).collect();
            if let Some(smaller) = p.find(&trial)? {
                ids = smaller.rule_indices();
                core = smaller;
            }
        }
        Ok(core)
    }

    /// Check the original selected inequalities in Lean. Only the
    /// referenced inputs are substituted. No derived weights are trusted.
    pub fn lean(&self, plan: &BoundsPlan, x: &[i64]) -> Result<String, String> {
        let p = Problem::new(plan, x)?;
        self.lean_problem(&p)
    }

    fn lean_problem(&self, p: &Problem<'_>) -> Result<String, String> {
        self.check(p)?;
        let x = p.x;
        let mut text = String::from("import Std\n\ntheorem impossible (_y : Nat → Int)\n");
        let term = |s| match s {
            Slot::Input(i) => format!("({} : Int)", x[i]),
            Slot::Output(i) => format!("_y {i}"),
        };
        for (k, &source) in self.cycle.iter().enumerate() {
            let inequality = match source {
                Limit::Minimum(i) | Limit::Maximum(i) => {
                    let r = p.rules[i];
                    let diff = format!("{} - {}", term(r.to), term(r.from));
                    if matches!(source, Limit::Minimum(_)) {
                        format!("{} ≤ {diff}", r.min)
                    } else {
                        format!("{diff} ≤ {}", r.max)
                    }
                }
                Limit::I64Min(i) => format!("{} ≤ _y {i}", i64::MIN),
                Limit::I64Max(i) => format!("_y {i} ≤ {}", i64::MAX),
            };
            writeln!(text, "    (_h{k} : {inequality})").unwrap();
        }
        text.push_str("    : False := by omega\n#print axioms impossible\n");
        Ok(text)
    }

    pub fn render(&self, plan: &BoundsPlan, x: &[i64]) -> Result<String, String> {
        let p = Problem::new(plan, x)?;
        let sum = self.check(&p)?;
        let mut text = String::new();
        let name = |s| match s {
            Slot::Input(i) => format!("({} from x[{i}])", x[i]),
            Slot::Output(i) => format!("y[{i}]"),
        };
        for &source in &self.cycle {
            match source {
                Limit::Minimum(i) | Limit::Maximum(i) => {
                    let r = p.rules[i];
                    let (op, bound) = if matches!(source, Limit::Minimum(_)) {
                        (">=", r.min)
                    } else {
                        ("<=", r.max)
                    };
                    writeln!(
                        text,
                        "rule {i}: {} - {} {op} {bound}",
                        name(r.to),
                        name(r.from)
                    )
                    .unwrap();
                }
                Limit::I64Min(i) => writeln!(text, "i64: y[{i}] >= {}", i64::MIN).unwrap(),
                Limit::I64Max(i) => writeln!(text, "i64: y[{i}] <= {}", i64::MAX).unwrap(),
            }
        }
        writeln!(text, "After converting to <= and adding: 0 <= {sum}.").unwrap();
        Ok(text)
    }
}

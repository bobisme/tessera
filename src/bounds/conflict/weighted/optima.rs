//! Every optimum is complementary to the same optimal circulation.
use super::{Allowance, BoundsPlan, Edge, Network, Problem, WeightedRepair};
use std::{cmp::Reverse, collections::BinaryHeap, ops::RangeInclusive};
mod interview;
pub use interview::{
    AlternatingInterview, Boundary, CutChallenge, CutFormula, DecisionBlock, InternalInterview,
    Interview, LayerInterview, MiddleInterview, QuestionBook, QuestionTree, Replay, Separator,
    WidthInterview,
};

/// Indices in the allowance list or output array, respectively.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Change(usize),
    Output(usize),
}

/// A nonempty set of optimal schedules, possibly restricted by earlier answers.
#[derive(Clone)]
pub struct Optima<'a> {
    plan: &'a BoundsPlan,
    x: &'a [i64],
    policy: &'a [Allowance],
    priced: Vec<Edge>,
    edges: Vec<Edge>,
    answers: Vec<(Choice, i128)>,
    sample: WeightedRepair,
}

impl WeightedRepair {
    /// Verify this certificate first. A blocked policy has no optima.
    pub fn optima<'a>(
        &self,
        plan: &'a BoundsPlan,
        x: &'a [i64],
        policy: &'a [Allowance],
    ) -> Result<Option<Optima<'a>>, String> {
        let p = Problem::new(plan, x)?;
        let net = Network::new(&p, policy)?;
        self.check(&p, policy, &net)?;
        let Self::Optimal { flow, .. } = self else {
            return Ok(None);
        };
        let mut edges = vec![];
        net.residual(policy, flow, |e, _, _, _| edges.push(e));
        Ok(Some(Optima {
            plan,
            x,
            policy,
            priced: net.edges[net.hard..].to_vec(),
            edges,
            answers: vec![],
            sample: self.clone(),
        }))
    }
}

impl Optima<'_> {
    pub fn example(&self) -> &WeightedRepair {
        &self.sample
    }

    /// Prove that the residual constraints describe exactly the minimum-cost
    /// assignments satisfying the answers so far, for this concrete instance.
    pub fn lean(&self) -> Result<String, String> {
        let mut text = self.sample.lean(self.plan, self.x, self.policy)?;
        let WeightedRepair::Optimal { cost, witness, .. } = &self.sample else {
            unreachable!()
        };
        let name = |c| match c {
            Choice::Change(i) => format!("d{i}"),
            Choice::Output(i) => format!("y{i}"),
        };
        let args = (0..self.policy.len())
            .map(Choice::Change)
            .chain((0..witness.len()).map(Choice::Output))
            .map(name)
            .collect::<Vec<_>>()
            .join(" ");
        let vertex = |i: usize| {
            if i == 0 {
                "(0 : Int)".into()
            } else {
                format!("y{}", i - 1)
            }
        };
        let mut residual = self
            .edges
            .iter()
            .map(|e| format!("{} - {} ≤ {}", vertex(e.to), vertex(e.from), e.weight))
            .collect::<Vec<_>>();
        let mut total = String::from("(0 : Int)");
        for (i, a) in self.policy.iter().enumerate() {
            total.push_str(&format!(" + {} * d{i}", a.unit_cost));
            let (u, v, w) = self.coordinate(Choice::Change(i))?;
            residual.push(format!("d{i} = {} - {} - ({w})", vertex(v), vertex(u)));
        }
        let mut original = format!("fits {args} ∧ {total} = {cost}");
        for &(c, v) in &self.answers {
            original.push_str(&format!(" ∧ {} = {v}", name(c)));
        }
        let residual = residual.join(" ∧\n  ");
        text.push_str(&format!(
            "
namespace WeightedRepair
set_option maxHeartbeats 4000000
def remaining ({args} : Int) : Prop :=
  {residual}
theorem exactSet ({args} : Int) :
    remaining {args} ↔ {original} := by
  unfold remaining fits
  constructor <;> intro _h <;> omega
#print axioms exactSet
end WeightedRepair
"
        ));
        Ok(text)
    }

    fn values(&self) -> Vec<i128> {
        let WeightedRepair::Optimal { witness, .. } = &self.sample else {
            unreachable!()
        };
        std::iter::once(0)
            .chain(witness.iter().copied().map(i128::from))
            .collect()
    }

    /// Positive prices force the least possible edits for a given schedule.
    pub fn changes_for(&self, y: &[i64]) -> Option<Vec<u64>> {
        if y.len() != self.plan.source().1 {
            return None;
        }
        let value = |i: usize| if i == 0 { 0 } else { i128::from(y[i - 1]) };
        let excess = |e: &Edge| value(e.to) - value(e.from) - e.weight;
        if self.edges.iter().any(|e| excess(e) > 0) {
            return None;
        }
        self.priced
            .iter()
            .map(|e| u64::try_from(excess(e).max(0)).ok())
            .collect()
    }

    // A saturated priced edge has its reverse in the residual graph:
    // the change equals y[to] - y[from] - weight. Otherwise it is zero.
    fn coordinate(&self, c: Choice) -> Result<(usize, usize, i128), String> {
        match c {
            Choice::Output(i) if i < self.plan.source().1 => Ok((0, i + 1, 0)),
            Choice::Change(j) if j < self.policy.len() => {
                let WeightedRepair::Optimal { flow, .. } = &self.sample else {
                    unreachable!()
                };
                let e = self.priced[j];
                if flow[flow.len() - self.policy.len() + j] == u128::from(self.policy[j].unit_cost)
                {
                    Ok((e.from, e.to, e.weight))
                } else {
                    Ok((0, 0, 0))
                }
            }
            _ => Err("unknown repair choice".into()),
        }
    }

    // Relative to a feasible sample, all arc weights are nonnegative.
    // Domain bounds keep every vertex reachable from every other vertex.
    fn distances(&self, y: &[i128], source: usize, reverse: bool) -> Vec<i128> {
        let mut adj = vec![vec![]; y.len()];
        for e in &self.edges {
            let (a, b) = if reverse {
                (e.to, e.from)
            } else {
                (e.from, e.to)
            };
            adj[a].push((b, e.weight + y[e.from] - y[e.to]));
        }
        let mut d = vec![i128::MAX; y.len()];
        d[source] = 0;
        let mut heap = BinaryHeap::from([Reverse((0, source))]);
        while let Some(Reverse((cost, a))) = heap.pop() {
            if cost != d[a] {
                continue;
            }
            for &(b, w) in &adj[a] {
                if cost + w < d[b] {
                    d[b] = cost + w;
                    heap.push(Reverse((d[b], b)));
                }
            }
        }
        d
    }

    /// Exact inclusive interval. Different coordinates can be correlated.
    pub fn range(&self, c: Choice) -> Result<RangeInclusive<i128>, String> {
        let (a, b, w) = self.coordinate(c)?;
        if a == b {
            return Ok(-w..=-w);
        }
        let y = self.values();
        let base = y[b] - y[a] - w;
        Ok(base - self.distances(&y, b, false)[a]..=base + self.distances(&y, a, false)[b])
    }

    /// Prefer the widest unresolved edit, then the widest output.
    /// Break ties by original index. None means the whole proposal is fixed.
    pub fn question(&self) -> Option<Choice> {
        let mut width = 0;
        let mut ask = None;
        for j in 0..self.policy.len() {
            let c = Choice::Change(j);
            let r = self.range(c).expect("valid allowance");
            if r.end() - r.start() > width {
                width = r.end() - r.start();
                ask = Some(c);
            }
        }
        if ask.is_some() {
            return ask;
        }
        let y = self.values();
        let up = self.distances(&y, 0, false);
        let down = self.distances(&y, 0, true);
        for i in 1..y.len() {
            if up[i] + down[i] > width {
                width = up[i] + down[i];
                ask = Some(Choice::Output(i - 1));
            }
        }
        ask
    }

    /// Keep exactly the optima with this answer. The original set is unchanged.
    pub fn select(&self, c: Choice, value: i128) -> Result<Self, String> {
        let (a, b, w) = self.coordinate(c)?;
        if !self.range(c)?.contains(&value) {
            return Err("choice outside optimal range".into());
        }
        let mut next = self.clone();
        next.answers.push((c, value));
        let mut y = self.values();
        let target = value + w;
        let delta = target - (y[b] - y[a]);
        if delta != 0 {
            let (s, t) = if delta > 0 { (a, b) } else { (b, a) };
            // Clipping shortest distances at the desired increase preserves
            // every nonnegative reduced inequality and attains it at t.
            let d = self.distances(&y, s, false);
            debug_assert!(d[t] >= delta.abs());
            for (v, shift) in y.iter_mut().zip(d) {
                *v += shift.min(delta.abs());
            }
        }
        if a != b {
            let source = match c {
                Choice::Change(j) => self.policy[j].side,
                Choice::Output(i) => super::Limit::I64Max(i),
            };
            next.edges.push(Edge {
                from: a,
                to: b,
                weight: target,
                source,
            });
            next.edges.push(Edge {
                from: b,
                to: a,
                weight: -target,
                source,
            });
        }
        let output = y[1..]
            .iter()
            .map(|v| i64::try_from(v - y[0]).map_err(|_| "invalid optimal output"))
            .collect::<Result<Vec<_>, _>>()?;
        let edits = next.changes_for(&output).ok_or("invalid optimal choice")?;
        let WeightedRepair::Optimal {
            changes, witness, ..
        } = &mut next.sample
        else {
            unreachable!()
        };
        *changes = edits;
        *witness = output;
        next.sample.verify(self.plan, self.x, self.policy)?;
        Ok(next)
    }
}

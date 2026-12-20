//! Minimum weighted relaxation via the dual minimum-cost circulation.
use super::Slot;
use super::{
    BoundsPlan, Conflict, Difference, Edge, Limit, Problem, Relaxation, relax, repair::bound,
};
use crate::bounds::BoundsProgram;
use std::fmt::Write;
mod optima;
pub use optima::{
    AlternatingInterview, Boundary, Choice, CutChallenge, CutFormula, DecisionBlock,
    InternalInterview, Interview, LayerInterview, MiddleInterview, Optima, QuestionBook,
    QuestionTree, Replay, Separator, WidthInterview,
};

/// Only explicitly listed sides may change. Prices are positive and
/// linear in the number of integer units relaxed.
#[derive(Debug, Clone, Copy)]
pub struct Allowance {
    pub side: Limit,
    pub unit_cost: u32,
    pub max_change: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WeightedRepair {
    /// A contradiction even with all permitted changes at their limits.
    Blocked(Conflict),
    Optimal {
        /// Amounts in allowance order, including zeros.
        changes: Vec<u64>,
        cost: u128,
        witness: Vec<i64>,
        /// Multipliers for the fully relaxed bounds, then the priced
        /// bounds. Check with `verify` against the original inputs.
        flow: Vec<u128>,
    },
}

fn apply(rules: &mut [Difference], side: Limit, amount: u64) -> Result<(), String> {
    let b = bound(rules, side).ok_or("unknown or protected bound")?;
    let delta = if matches!(side, Limit::Minimum(_)) {
        -i128::from(amount)
    } else {
        i128::from(amount)
    };
    *b = i64::try_from(i128::from(*b) + delta).map_err(|_| "adjusted bound outside i64")?;
    Ok(())
}

struct Network {
    full: Vec<Difference>,
    edges: Vec<Edge>,
    hard: usize,
}

impl Network {
    fn new(p: &Problem<'_>, policy: &[Allowance]) -> Result<Self, String> {
        let mut full = p.rules.to_vec();
        let mut seen = vec![[false; 2]; full.len()];
        for a in policy {
            if a.unit_cost == 0 {
                return Err("expected positive unit cost".into());
            }
            let (i, j) = match a.side {
                Limit::Minimum(i) => (i, 0),
                Limit::Maximum(i) => (i, 1),
                _ => return Err("integer limits are protected".into()),
            };
            let row = seen.get_mut(i).ok_or("unknown rule")?;
            if row[j] {
                return Err("duplicate allowance".into());
            }
            row[j] = true;
            apply(&mut full, a.side, a.max_change)?;
        }
        // The hard copy limits how far a priced inequality can move.
        let mut edges = Problem { rules: &full, ..*p }.edges(0..full.len())?;
        let hard = edges.len();
        for a in policy {
            edges.push(p.edge(a.side).ok_or("unknown rule")?);
        }
        Ok(Self { full, edges, hard })
    }

    fn residual(
        &self,
        policy: &[Allowance],
        flow: &[u128],
        mut visit: impl FnMut(Edge, usize, bool, Option<u128>),
    ) {
        for (id, &edge) in self.edges.iter().enumerate() {
            let cap = id
                .checked_sub(self.hard)
                .map(|j| u128::from(policy[j].unit_cost));
            if cap.is_none_or(|c| flow[id] < c) {
                visit(edge, id, true, cap.map(|c| c - flow[id]));
            }
            if flow[id] > 0 {
                visit(
                    Edge {
                        from: edge.to,
                        to: edge.from,
                        weight: -edge.weight,
                        source: edge.source,
                    },
                    id,
                    false,
                    Some(flow[id]),
                );
            }
        }
    }

    fn optimize(&self, p: &Problem<'_>, policy: &[Allowance]) -> Result<WeightedRepair, String> {
        let mut flow = vec![0u128; self.edges.len()];
        // Rule out an unbounded dual before cancellation: a negative
        // cycle of hard edges survives every allowed relaxation.
        if let Relaxation::Cycle(ids) = relax(p.outputs + 1, &self.edges[..self.hard])? {
            return Ok(WeightedRepair::Blocked(Conflict {
                cycle: ids.into_iter().map(|i| self.edges[i].source).collect(),
            }));
        }
        let mut residual = vec![];
        let mut origins = vec![];
        loop {
            residual.clear();
            origins.clear();
            self.residual(policy, &flow, |edge, id, forward, capacity| {
                residual.push(edge);
                origins.push((id, forward, capacity));
            });
            match relax(p.outputs + 1, &residual)? {
                Relaxation::Cycle(ids) => {
                    // Cancel a whole bottleneck at once. Reverse arcs can
                    // undo an earlier choice when conflicts overlap.
                    let Some(amount) = ids.iter().filter_map(|&i| origins[i].2).min() else {
                        return Ok(WeightedRepair::Blocked(Conflict {
                            cycle: ids.iter().map(|&i| residual[i].source).collect(),
                        }));
                    };
                    for i in ids {
                        let (id, forward, _) = origins[i];
                        flow[id] = if forward {
                            flow[id].checked_add(amount).ok_or("flow overflow")?
                        } else {
                            flow[id] - amount
                        };
                    }
                }
                Relaxation::Distances(d) => {
                    let witness = d[1..]
                        .iter()
                        .map(|v| {
                            v.checked_sub(d[0])
                                .and_then(|v| i64::try_from(v).ok())
                                .ok_or("invalid repair potential")
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    let changes = self.edges[self.hard..]
                        .iter()
                        .map(|e| {
                            u64::try_from((d[e.to] - d[e.from] - e.weight).max(0))
                                .map_err(|_| "invalid repair amount")
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    let cost = price(policy, &changes)?;
                    return Ok(WeightedRepair::Optimal {
                        changes,
                        cost,
                        witness,
                        flow,
                    });
                }
            }
        }
    }
}

fn price(policy: &[Allowance], changes: &[u64]) -> Result<u128, String> {
    policy.iter().zip(changes).try_fold(0u128, |sum, (a, &d)| {
        sum.checked_add(u128::from(a.unit_cost) * u128::from(d))
            .ok_or_else(|| "repair cost overflow".into())
    })
}

impl BoundsPlan {
    /// Return one global minimum for these inputs without changing the
    /// plan. Omitted bounds, input values and integer limits stay fixed.
    pub fn weighted_repair(
        &self,
        x: &[i64],
        policy: &[Allowance],
    ) -> Result<WeightedRepair, String> {
        let p = Problem::new(self, x)?;
        let network = Network::new(&p, policy)?;
        let result = network.optimize(&p, policy)?;
        result.check(&p, policy, &network)?;
        Ok(result)
    }
}

impl WeightedRepair {
    /// Emit a standalone, instance-specific proof from the original rules.
    /// The optimality proof quantifies over every allowed combination and
    /// output assignment; it does not assume the flow algorithm is sound.
    pub fn lean(
        &self,
        plan: &BoundsPlan,
        x: &[i64],
        policy: &[Allowance],
    ) -> Result<String, String> {
        let p = Problem::new(plan, x)?;
        let net = Network::new(&p, policy)?;
        self.check(&p, policy, &net)?;
        let (changes, cost, witness) = match self {
            Self::Blocked(c) => {
                return c.lean_problem(&Problem {
                    rules: &net.full,
                    ..p
                });
            }
            Self::Optimal {
                changes,
                cost,
                witness,
                ..
            } => (changes, cost, witness),
        };
        let mut args = vec![];
        let mut values = vec![];
        let mut terms = vec![];
        let mut conditions = vec![];
        let mut sides: Vec<_> = p
            .rules
            .iter()
            .map(|r| (r.min.to_string(), r.max.to_string()))
            .collect();
        for (j, a) in policy.iter().enumerate() {
            args.push(format!("d{j}"));
            values.push(changes[j].to_string());
            terms.push(format!("{} * d{j}", a.unit_cost));
            conditions.push(format!("0 ≤ d{j} ∧ d{j} ≤ {}", a.max_change));
            match a.side {
                Limit::Minimum(i) => sides[i].0 = format!("({}) - d{j}", p.rules[i].min),
                Limit::Maximum(i) => sides[i].1 = format!("({}) + d{j}", p.rules[i].max),
                _ => unreachable!(),
            }
        }
        for (i, y) in witness.iter().enumerate() {
            args.push(format!("y{i}"));
            values.push(format!("({y})"));
            conditions.push(format!("{} ≤ y{i} ∧ y{i} ≤ {}", i64::MIN, i64::MAX));
        }
        let term = |s| match s {
            Slot::Input(i) => format!("({} : Int)", x[i]),
            Slot::Output(i) => format!("y{i}"),
        };
        for (r, (lo, hi)) in p.rules.iter().zip(sides) {
            let diff = format!("{} - {}", term(r.to), term(r.from));
            conditions.push(format!("{lo} ≤ {diff} ∧ {diff} ≤ {hi}"));
        }
        let args = args.join(" ");
        let total = if terms.is_empty() {
            "(0 : Int)".into()
        } else {
            terms.join(" + ")
        };
        let mut text = String::from(
            "import Std\nnamespace WeightedRepair\nset_option maxHeartbeats 4000000\n",
        );
        writeln!(
            text,
            "def fits ({args} : Int) : Prop :=\n  {}",
            conditions.join(" ∧\n  ")
        )
        .unwrap();
        let paid = if policy.is_empty() {
            "(0 : Int)".into()
        } else {
            policy
                .iter()
                .zip(changes)
                .map(|(a, d)| format!("({} : Int) * {d}", a.unit_cost))
                .collect::<Vec<_>>()
                .join(" + ")
        };
        writeln!(
            text,
            "theorem attainable : fits {} ∧ {paid} = {cost} := by unfold fits; decide",
            values.join(" ")
        )
        .unwrap();
        writeln!(text,"theorem minimal ({args} : Int) (_h : fits {args}) :\n    {cost} ≤ {total} := by\n  unfold fits at _h\n  omega").unwrap();
        text.push_str("#print axioms attainable\n#print axioms minimal\nend WeightedRepair\n");
        Ok(text)
    }

    /// Replay a contradiction or check primal feasibility and complementary
    /// slackness. This never invokes the optimizer.
    pub fn verify(&self, plan: &BoundsPlan, x: &[i64], policy: &[Allowance]) -> Result<(), String> {
        let p = Problem::new(plan, x)?;
        self.check(&p, policy, &Network::new(&p, policy)?)
    }

    fn check(&self, p: &Problem<'_>, policy: &[Allowance], net: &Network) -> Result<(), String> {
        let (changes, cost, witness, flow) = match self {
            Self::Blocked(c) => {
                return c
                    .check(&Problem {
                        rules: &net.full,
                        ..*p
                    })
                    .map(|_| ());
            }
            Self::Optimal {
                changes,
                cost,
                witness,
                flow,
            } => (changes, cost, witness, flow),
        };
        if changes.len() != policy.len()
            || witness.len() != p.outputs
            || flow.len() != net.edges.len()
            || *cost != price(policy, changes)?
        {
            return Err("invalid repair dimensions or price".into());
        }
        let mut rules = p.rules.to_vec();
        for (a, &d) in policy.iter().zip(changes) {
            if d > a.max_change {
                return Err("repair exceeds allowance".into());
            }
            apply(&mut rules, a.side, d)?;
        }
        if !BoundsProgram::accepts(&rules, p.x, witness) {
            return Err("infeasible repair witness".into());
        }
        let value = |i: usize| {
            if i == 0 {
                0
            } else {
                i128::from(witness[i - 1])
            }
        };
        let mut balance = vec![0i128; p.outputs + 1];
        for (id, (e, &amount)) in net.edges.iter().zip(flow).enumerate() {
            let paid = if id < net.hard {
                0
            } else {
                let j = id - net.hard;
                let cap = u128::from(policy[j].unit_cost);
                if amount > cap || (changes[j] > 0 && amount != cap) {
                    return Err("invalid price multiplier".into());
                }
                i128::from(changes[j])
            };
            if amount == 0 {
                continue;
            }
            if value(e.to) - value(e.from) != e.weight + paid {
                return Err("positive multiplier on slack constraint".into());
            }
            let f = i128::try_from(amount).map_err(|_| "multiplier overflow")?;
            balance[e.from] = balance[e.from].checked_sub(f).ok_or("balance overflow")?;
            balance[e.to] = balance[e.to].checked_add(f).ok_or("balance overflow")?;
        }
        if balance.iter().any(|&v| v != 0) {
            return Err("unbalanced certificate".into());
        }
        Ok(())
    }
}

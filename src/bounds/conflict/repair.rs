//! Sensitivity of a single directed difference bound.
use super::{BoundsPlan, Conflict, Difference, Edge, Limit, Problem, Slot};
use crate::bounds::BoundsProgram;
use std::fmt::Write;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repair {
    pub side: Limit,
    pub before: i64,
    pub after: i64,
    /// One assignment satisfying the full specification after this edit.
    pub witness: Vec<i64>,
    /// Still contradictory if the edit is reduced by one unit.
    pub obstruction: Conflict,
}

pub(super) fn bound(rules: &mut [Difference], side: Limit) -> Option<&mut i64> {
    match side {
        Limit::Minimum(i) => Some(&mut rules.get_mut(i)?.min),
        Limit::Maximum(i) => Some(&mut rules.get_mut(i)?.max),
        _ => None,
    }
}

impl Conflict {
    /// Enumerate the least sufficient relaxation of each repairable rule
    /// side. Any successful single change must touch this contradiction.
    /// Stream witnesses so a long cycle does not allocate a square matrix.
    pub fn repairs<'a>(
        &self,
        plan: &'a BoundsPlan,
        x: &'a [i64],
    ) -> Result<impl Iterator<Item = Result<Repair, String>> + 'a + use<'a>, String> {
        let p = Problem::new(plan, x)?;
        self.check(&p)?;
        let mut sides = self.cycle.clone();
        sides.retain(|s| matches!(s, Limit::Minimum(_) | Limit::Maximum(_)));
        sides.sort_unstable_by_key(|s| match *s {
            Limit::Minimum(i) => (i, false),
            Limit::Maximum(i) => (i, true),
            _ => unreachable!(),
        });
        sides.dedup();
        let edges = p.edges(0..p.rules.len())?;
        Ok(sides.into_iter().filter_map(move |side| {
            p.repair(side, &edges)
                .and_then(|result| {
                    if let Some(r) = &result {
                        r.verify(plan, x)?;
                    }
                    Ok(result)
                })
                .transpose()
        }))
    }
}

impl Problem<'_> {
    fn repair(&self, side: Limit, edges: &[Edge]) -> Result<Option<Repair>, String> {
        let removed = self.edge(side).ok_or("unknown repair side")?;
        // For a removed edge u -> v of weight w, the tightest return
        // path costs d(v,u). The repaired weight must be at least -d(v,u).
        // Domain edges connect every vertex to zero in both directions.
        let n = self.outputs + 1;
        let mut dist = vec![None; n];
        let mut pred = vec![None; n];
        dist[removed.to] = Some(0i128);
        for round in 0..n {
            let mut changed = false;
            for &e in edges.iter().chain(edges.iter().rev()) {
                if e.source == side {
                    continue;
                }
                let Some(start) = dist[e.from] else { continue };
                let next = start.checked_add(e.weight).ok_or("repair path overflow")?;
                if dist[e.to].is_none_or(|old| next < old) {
                    dist[e.to] = Some(next);
                    pred[e.to] = Some(e);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
            // Another negative cycle survives even after full removal.
            if round + 1 == n {
                return Ok(None);
            }
        }
        let cost = dist[removed.from].ok_or("missing return path")?;
        let delta = cost
            .checked_add(removed.weight)
            .and_then(i128::checked_neg)
            .ok_or("repair distance overflow")?;
        if delta <= 0 {
            return Err("expected a contradictory bound".into());
        }
        let (before, sign) = match side {
            Limit::Minimum(i) => (self.rules[i].min, -1i128),
            Limit::Maximum(i) => (self.rules[i].max, 1),
            _ => unreachable!(),
        };
        let Ok(amount) = u64::try_from(delta) else {
            return Ok(None);
        };
        let Ok(after) = i64::try_from(i128::from(before) + sign * i128::from(amount)) else {
            return Ok(None);
        };
        // Distances themselves realize equality. Translate the whole
        // assignment so the constant vertex is exactly zero.
        let zero = dist[0].ok_or("unreachable constant")?;
        let witness = dist[1..]
            .iter()
            .map(|d| {
                d.and_then(|v| v.checked_sub(zero))
                    .and_then(|v| i64::try_from(v).ok())
                    .ok_or("invalid repair assignment")
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut cycle = vec![];
        let mut at = removed.from;
        while at != removed.to {
            if cycle.len() >= n {
                return Err("cyclic predecessor chain".into());
            }
            let edge = pred[at].ok_or("missing repair predecessor")?;
            cycle.push(edge.source);
            at = edge.from;
        }
        cycle.reverse();
        cycle.push(side);
        Ok(Some(Repair {
            side,
            before,
            after,
            witness,
            obstruction: Conflict { cycle },
        }))
    }
}

impl Repair {
    pub fn amount(&self) -> u64 {
        self.before.abs_diff(self.after)
    }

    /// Independently check the attainable and impossible sides of the
    /// threshold. No shortest-path search or recompilation is needed.
    pub fn verify(&self, plan: &BoundsPlan, x: &[i64]) -> Result<(), String> {
        let p = Problem::new(plan, x)?;
        let mut rules = p.rules.to_vec();
        let field = bound(&mut rules, self.side).ok_or("invalid repair side")?;
        let smaller = match self.side {
            Limit::Minimum(_) if self.after < self.before => self.after + 1,
            Limit::Maximum(_) if self.after > self.before => self.after - 1,
            _ => return Err("expected a strict relaxation".into()),
        };
        if *field != self.before {
            return Err("original bound changed".into());
        }
        *field = self.after;
        if self.witness.len() != p.outputs || !BoundsProgram::accepts(&rules, x, &self.witness) {
            return Err("invalid repair witness".into());
        }
        *bound(&mut rules, self.side).unwrap() = smaller;
        self.obstruction.check(&Problem { rules: &rules, ..p })?;
        Ok(())
    }

    /// Prove feasibility and minimality for concrete inputs, directly
    /// against every original rule and the signed output domain.
    pub fn lean(&self, plan: &BoundsPlan, x: &[i64]) -> Result<String, String> {
        self.verify(plan, x)?;
        let p = Problem::new(plan, x)?;
        let term = |s| match s {
            Slot::Input(i) => format!("({} : Int)", x[i]),
            Slot::Output(i) => format!("y{i}"),
        };
        let mut conditions = vec![];
        for i in 0..p.outputs {
            conditions.push(format!("{} ≤ y{i} ∧ y{i} ≤ {}", i64::MIN, i64::MAX));
        }
        for (i, r) in p.rules.iter().enumerate() {
            let lo = if self.side == Limit::Minimum(i) {
                format!("({}) - change", r.min)
            } else {
                r.min.to_string()
            };
            let hi = if self.side == Limit::Maximum(i) {
                format!("({}) + change", r.max)
            } else {
                r.max.to_string()
            };
            let diff = format!("{} - {}", term(r.to), term(r.from));
            conditions.push(format!("{lo} ≤ {diff} ∧ {diff} ≤ {hi}"));
        }
        let vars = (0..p.outputs)
            .map(|i| format!("y{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let values = self
            .witness
            .iter()
            .map(|v| format!("({v})"))
            .collect::<Vec<_>>()
            .join(" ");
        let amount = self.amount();
        let mut text = String::from("import Std\nnamespace BoundsRepair\n");
        writeln!(
            text,
            "def fits (change {vars} : Int) : Prop :=\n  {}",
            conditions.join(" ∧\n  ")
        )
        .unwrap();
        writeln!(
            text,
            "theorem attainable : fits {amount} {values} := by unfold fits; decide"
        )
        .unwrap();
        writeln!(text,"theorem minimal (change {vars} : Int) (h : fits change {vars}) :\n    {amount} ≤ change := by\n  unfold fits at h\n  omega").unwrap();
        text.push_str("#print axioms attainable\n#print axioms minimal\nend BoundsRepair\n");
        Ok(text)
    }
}

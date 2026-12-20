//! Exact depth of a lower-bound proof that can answer r questions
//! adaptively before committing to one schedule and its single flips.
use super::{Optima, Order, QuestionBook, bits, target};
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
struct Entry {
    pivot: usize,
    // Index r is the strongest bound with at most r adaptive answers.
    // Repeat the last entry indefinitely once minimax is attained.
    profile: Vec<usize>,
}
impl Entry {
    fn bound(&self, r: usize) -> usize {
        self.profile[r.min(self.profile.len() - 1)]
    }
}

#[derive(Clone, Debug)]
pub struct LayerInterview {
    order: Order,
    lows: Vec<i64>,
    table: BTreeMap<u64, Entry>,
}

impl QuestionBook {
    /// Exact minimax and minimum adaptive rounds before a single-flip
    /// witness. Budget counts layer representatives in all subproblems.
    /// Returns None for unsupported orders or insufficient budget.
    pub fn layered(
        &self,
        set: &Optima<'_>,
        block: usize,
        mut budget: usize,
    ) -> Result<Option<LayerInterview>, String> {
        let Some((order, lows)) = target(set, block)? else {
            return Ok(None);
        };
        let mut plan = LayerInterview {
            order,
            lows,
            table: BTreeMap::new(),
        };
        if plan.solve(plan.order.all, &mut budget).is_none() {
            return Ok(None);
        }
        plan.check()?;
        Ok(Some(plan))
    }
}

impl LayerInterview {
    // Strip the minimal layer. Each member must precede every remaining
    // vertex. Asking any member gives isomorphic children, so always ask
    // the lowest numbered remaining representative.
    fn layers(&self, mut mask: u64) -> Option<Vec<u64>> {
        let mut layers = vec![];
        while mask != 0 {
            let layer = bits(mask)
                .filter(|&i| self.order.below[i] & mask == 0)
                .fold(0, |m, i| m | (1 << i));
            if layer == 0 || bits(layer).any(|i| self.order.above[i] & mask != mask ^ layer) {
                return None;
            }
            layers.push(layer);
            mask ^= layer;
        }
        Some(layers)
    }

    fn solve(&mut self, mask: u64, left: &mut usize) -> Option<()> {
        if mask == 0 || self.table.contains_key(&mask) {
            return Some(());
        }
        let layers = self.layers(mask)?;
        let mut pivot = 0;
        let mut costs = vec![usize::MAX; mask.count_ones() as usize + 1];
        let mut prev = 0;
        let mut base = 0;
        for layer in layers {
            *left = left.checked_sub(1)?;
            base = base.max((prev | layer).count_ones() as usize);
            prev = layer;
            let i = layer.trailing_zeros() as usize;
            let [low, high] = self.order.children(mask, i);
            self.solve(low, left)?;
            self.solve(high, left)?;
            let child = |m, r| self.table.get(&m).map_or(0, |e| e.bound(r));
            let cost = |r| 1 + child(low, r).max(child(high, r));
            if cost(64) < *costs.last()? {
                pivot = i;
            }
            for (r, value) in costs[1..].iter_mut().enumerate() {
                *value = (*value).min(cost(r));
            }
        }
        costs[0] = base;
        while costs.len() > 1 && costs.last() == costs.get(costs.len() - 2) {
            costs.pop();
        }
        self.table.insert(
            mask,
            Entry {
                pivot,
                profile: costs,
            },
        );
        Some(())
    }

    /// All bounds up to and including the first round attaining minimax.
    pub fn bounds_by_round(&self) -> &[usize] {
        &self.table[&self.order.all].profile
    }
    pub fn rounds(&self) -> usize {
        self.bounds_by_round().len() - 1
    }
    pub fn depth(&self) -> usize {
        self.bounds_by_round()[self.rounds()]
    }
    pub fn states(&self) -> usize {
        self.table.len()
    }
    /// For a positive round limit below the minimum, exhibit an opening
    /// output and the remaining bounds after its low and high answers.
    /// Neither child can force enough questions with one fewer round.
    pub fn refutation(&self, rounds: usize) -> Option<(usize, [usize; 2])> {
        if rounds == 0 || rounds >= self.rounds() {
            return None;
        }
        let mask = self.order.all;
        for layer in self.layers(mask)? {
            let i = layer.trailing_zeros() as usize;
            let bounds = self
                .order
                .children(mask, i)
                .map(|m| self.table.get(&m).map_or(0, |v| v.bound(rounds - 1)));
            if 1 + bounds[0].max(bounds[1]) == self.bounds_by_round()[rounds] {
                return Some((self.order.vertices[i] - 1, bounds));
            }
        }
        None
    }
    pub fn verify(&self, set: &Optima<'_>, block: usize) -> Result<(), String> {
        let Some((o, l)) = target(set, block)? else {
            return Err("unsupported block".into());
        };
        if o != self.order || l != self.lows {
            return Err("different target".into());
        }
        self.check()
    }

    fn check(&self) -> Result<(), String> {
        if !self.table.contains_key(&self.order.all) {
            return Err("missing root".into());
        }
        for (&mask, e) in &self.table {
            if mask == 0
                || mask & !self.order.all != 0
                || e.profile.is_empty()
                || e.profile.len() > 65
                || (e.profile.len() > 1 && e.bound(e.profile.len() - 2) == e.bound(64))
            {
                return Err("invalid proof profile".into());
            }
            // Incomparable vertices must be twins. For any legal schedule,
            // flippable bits lie in at most two adjacent layers. The cut
            // just above each layer realizes that entire adjacent pair.
            let mut base = 0;
            let mut moves = vec![];
            for i in bits(mask) {
                let twins = mask & !(self.order.above[i] | self.order.below[i]);
                let same = |j: usize| {
                    ((self.order.above[i] ^ self.order.above[j])
                        | (self.order.below[i] ^ self.order.below[j]))
                        & mask
                        == 0
                };
                if !bits(twins).all(same) {
                    return Err("non-layered order".into());
                }
                if i != twins.trailing_zeros() as usize {
                    continue;
                }
                let high = self.order.above[i] & mask;
                let valid = |x: u64| bits(x).all(|j| self.order.above[j] & mask & !x == 0);
                if !valid(high) {
                    return Err("illegal witness".into());
                }
                base = base.max(bits(mask).filter(|&j| valid(high ^ (1 << j))).count());
                let children = self.order.children(mask, i);
                if children
                    .iter()
                    .any(|m| *m != 0 && !self.table.contains_key(m))
                {
                    return Err("missing child".into());
                }
                moves.push((i, children));
            }
            if e.bound(0) != base {
                return Err("wrong single-schedule bound".into());
            }
            let mut attained = false;
            for r in 1..=mask.count_ones() as usize {
                let mut best = usize::MAX;
                for &(i, [a, b]) in &moves {
                    let child = |m| self.table.get(&m).map_or(0, |v| v.bound(r - 1));
                    let cost = 1 + child(a).max(child(b));
                    best = best.min(cost);
                    if r == mask.count_ones() as usize && i == e.pivot && cost == e.bound(64) {
                        attained = true;
                    }
                }
                if best != e.bound(r) {
                    return Err("incorrect adaptive bound".into());
                }
            }
            if !attained || e.profile.len() > mask.count_ones() as usize + 1 {
                return Err("invalid strategy".into());
            }
        }
        Ok(())
    }

    pub fn next(&self, answers: &[i64]) -> Result<Option<(usize, [i64; 2])>, String> {
        let mut mask = self.order.all;
        let mut answers = answers.iter();
        while mask != 0 {
            let i = self.table[&mask].pivot;
            let low = self.lows[i];
            let Some(&v) = answers.next() else {
                return Ok(Some((self.order.vertices[i] - 1, [low, low + 1])));
            };
            if v != low && v != low + 1 {
                return Err("answer outside binary window".into());
            }
            mask = self.order.children(mask, i)[usize::from(v != low)];
        }
        if answers.next().is_some() {
            return Err("extra answer".into());
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bounds::{BoundsPlan, Difference, Slot::*};
    #[test]
    fn a_plateau_does_not_finish_the_proof() {
        let rule = |from, to| Difference {
            from,
            to,
            min: 0,
            max: 1,
        };
        let mut rules: Vec<_> = (0..6).map(|i| rule(Input(0), Output(i))).collect();
        for (i, j) in [(0, 1), (1, 2), (2, 3), (2, 4), (3, 5), (4, 5)] {
            rules.push(rule(Output(i), Output(j)));
        }
        let p = BoundsPlan::compile(1, 6, &rules).unwrap();
        let set = p
            .weighted_repair(&[0], &[])
            .unwrap()
            .optima(&p, &[0], &[])
            .unwrap()
            .unwrap();
        let mut plan = QuestionBook::default()
            .layered(&set, 0, 1000)
            .unwrap()
            .unwrap();
        assert_eq!(plan.bounds_by_round(), [3, 3, 4]);
        assert!(plan.refutation(0).is_none());
        assert!(plan.refutation(2).is_none());
        let (_, costs) = plan.refutation(1).unwrap();
        assert_eq!(costs[0].max(costs[1]), 2);
        let root = plan.order.all;
        plan.table.get_mut(&root).unwrap().profile = vec![3, 4];
        assert!(plan.verify(&set, 0).is_err());
        plan.table.get_mut(&root).unwrap().profile = vec![3];
        assert!(plan.verify(&set, 0).is_err());
        plan.table.get_mut(&root).unwrap().profile = vec![3, 3, 4];
        plan.table.get_mut(&root).unwrap().pivot = 64;
        assert!(plan.verify(&set, 0).is_err());
    }
}

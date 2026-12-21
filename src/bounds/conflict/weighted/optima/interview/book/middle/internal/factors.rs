//! A question can disconnect a block. No later question can constrain
//! readings in another weakly connected component.
use super::{BTreeMap, Graph, Remaining, State};

#[test]
fn compare_joint_search_and_reject_bad_partitions() {
    use crate::bounds::{BoundsPlan, Difference, QuestionBook, Slot::*};
    let book = QuestionBook::default();
    for (k, len, slot) in [
        (2, 4, 1),
        (4, 4, 1),
        (8, 4, 1),
        (4, 4, 3),
        (8, 4, 3),
        (4, 6, 3),
        (4, 6, 5),
        (3, 8, 4),
        (3, 8, 7),
    ] {
        let n = len * k + 1;
        let rule = |from, to| Difference {
            from,
            to,
            min: 0,
            max: 1,
        };
        let mut rules: Vec<_> = (0..n).map(|i| rule(Input(0), Output(i))).collect();
        for i in (1..n).step_by(len) {
            for (a, b) in std::iter::once((0, i + slot)).chain((i..i + len - 1).map(|j| (j, j + 1)))
            {
                rules.push(rule(Output(a), Output(b)));
            }
        }
        let p = BoundsPlan::compile(1, n, &rules).unwrap();
        let set = p
            .weighted_repair(&[0], &[])
            .unwrap()
            .optima(&p, &[0], &[])
            .unwrap()
            .unwrap();
        let plan = book.factored(&set, 0, 10000).unwrap().unwrap();
        let joint = book.internal(&set, 0, 10000).unwrap().unwrap();
        joint.verify(&set, 0).unwrap();
        plan.verify(&set, 0).unwrap();
        assert_eq!(plan.depth(), joint.depth());
        if k == 8 && len == 4 {
            assert_eq!(plan.states() < joint.states(), slot == 3);
            let budget = plan.states().min(joint.states());
            let auto = book.automatic(&set, 0, budget).unwrap().unwrap();
            auto.verify(&set, 0).unwrap();
            assert_eq!((auto.states(), auto.depth()), (budget, joint.depth()));
            let mut dual = auto.graph.clone();
            std::mem::swap(&mut dual.before, &mut dual.after);
            assert_eq!(dual.prefer_factors(), slot == 3);
        }
        let (key, parts) = plan
            .states
            .iter()
            .find_map(|(key, s)| match s {
                State::Product { parts, .. } => Some((key, parts)),
                _ => None,
            })
            .unwrap();
        let g = plan.graph.restrict(key);
        let mut bad = parts.clone();
        bad.pop();
        assert!(g.check_partition(key, &bad).is_err());
        let mut bad = parts.clone();
        bad.push(parts[0].clone());
        assert!(g.check_partition(key, &bad).is_err());
        let bad: Vec<_> = key.iter().map(|&i| vec![i]).collect();
        assert!(g.check_partition(key, &bad).is_err());
        let mut bad = plan.clone();
        let Some(State::Product { depth, .. }) = bad.states.get_mut(key) else {
            panic!()
        };
        *depth -= 1;
        assert!(bad.verify(&set, 0).is_err());
    }
}

pub(super) fn depth(
    parts: &[Remaining],
    states: &BTreeMap<Remaining, State>,
) -> Result<usize, String> {
    parts.iter().try_fold(0usize, |total, part| {
        let child = states.get(part).ok_or("missing product factor")?;
        total
            .checked_add(child.depth())
            .ok_or_else(|| "invalid product depth".into())
    })
}

impl Graph {
    // A high answer just before a join can detach a prefix from a
    // shared source. Require a two-edge path into that join, so the
    // private predecessor is itself a possible internal question.
    // The transpose tests the same pattern for low answers.
    pub(super) fn prefer_factors(&self) -> bool {
        let joins = |before: &[Vec<usize>], after: &[Vec<usize>]| {
            before.iter().any(|row| {
                row.len() > 1
                    && row
                        .iter()
                        .any(|&i| before[i].is_empty() && after[i].len() > 1)
                    && row
                        .iter()
                        .any(|&j| !before[j].is_empty() && after[j].len() == 1)
            })
        };
        joins(&self.before, &self.after) || joins(&self.after, &self.before)
    }

    pub(super) fn factors(&self, key: &[usize]) -> Option<Vec<Remaining>> {
        let mut seen = vec![false; key.len()];
        let mut parts = vec![];
        for i in 0..key.len() {
            if seen[i] {
                continue;
            }
            let mut part = vec![];
            let mut work = vec![i];
            seen[i] = true;
            while let Some(v) = work.pop() {
                part.push(key[v]);
                for &j in self.before[v].iter().chain(&self.after[v]) {
                    if !seen[j] {
                        seen[j] = true;
                        work.push(j);
                    }
                }
            }
            if part.len() == key.len() {
                return None;
            }
            part.sort_unstable();
            parts.push(part);
        }
        (parts.len() > 1).then_some(parts)
    }

    // Check the partition directly, independently of traversal order.
    pub(super) fn check_partition(&self, key: &[usize], parts: &[Remaining]) -> Result<(), String> {
        if parts.len() < 2 {
            return Err("trivial product".into());
        }
        let mut owner = vec![None; key.len()];
        for (k, part) in parts.iter().enumerate() {
            if part.is_empty() {
                return Err("empty product factor".into());
            }
            for v in part {
                let i = key
                    .binary_search(v)
                    .map_err(|_| "unknown product reading")?;
                if owner[i].replace(k).is_some() {
                    return Err("overlapping product factors".into());
                }
            }
        }
        for (i, row) in self.after.iter().enumerate() {
            if owner[i].is_none() || row.iter().any(|&j| owner[i] != owner[j]) {
                return Err("incomplete or coupled product factors".into());
            }
        }
        Ok(())
    }
}

//! Two feasible schedules can force a wasted first question even when
//! neither schedule by itself establishes the full worst-case depth.
use super::{Node, Order, QuestionBook, QuestionTree, Step, bits};

impl QuestionBook {
    /// Enable paired lower bounds and compressed complete two/three-level
    /// strategies. The pivot budget still applies to recursive questions.
    pub fn with_conditional_bounds(mut self) -> Self {
        self.conditional = true;
        self
    }
}

impl Order {
    // A complete three-level order has only one possibly mixed level.
    // Ask the middle first, then at most one outer level. Flipping the
    // middle and the larger adjacent level gives the matching lower bound.
    pub(super) fn middle(&self, mask: u64) -> Option<Node> {
        let mut lower = 0;
        let mut upper = 0;
        for i in bits(mask) {
            if self.below[i] & mask == 0 {
                lower |= 1 << i;
            }
            if self.above[i] & mask == 0 {
                upper |= 1 << i;
            }
        }
        let mid = mask & !(lower | upper);
        if mid == 0
            || lower & upper != 0
            || bits(lower).any(|i| self.above[i] & mask != mid | upper)
            || bits(mid).any(|i| self.above[i] & mask != upper)
        {
            return None;
        }
        let (a, b, c) = (lower.count_ones(), mid.count_ones(), upper.count_ones());
        Some(Node {
            step: Step::Middle(mid),
            count: (1u128 << a) + (1u128 << b) + (1u128 << c) - 2,
            depth: (b + a.max(c)) as usize,
        })
    }

    pub(super) fn find_pair(&self, mask: u64, depth: usize) -> Option<[u64; 2]> {
        // Sweep thresholds on strict predecessor counts. A boundary
        // consists of maximal low bits and minimal high bits.
        let mut cuts = Vec::new();
        let mut high = mask;
        while high != 0 {
            let rank = |i: usize| (self.below[i] & mask).count_ones();
            let next = bits(high).map(rank).min()?;
            for i in bits(high) {
                if rank(i) == next {
                    high &= !(1 << i);
                }
            }
            let low = mask ^ high;
            let mut boundary = 0u64;
            for i in bits(mask) {
                if self.below[i] & high == 0 && self.above[i] & low == 0 {
                    boundary |= 1 << i;
                }
            }
            if boundary.count_ones() as usize + 1 < depth {
                continue;
            }
            for &(other, free) in &cuts {
                if free & boundary == 0 {
                    return Some([other, high]);
                }
            }
            cuts.push((high, boundary));
        }
        None
    }
}

impl QuestionTree {
    pub(super) fn check_middle(&self, mask: u64, m: u64, node: &Node) -> Result<(), String> {
        if m == 0 || m & mask != m {
            return Err("invalid middle".into());
        }
        let i = m.trailing_zeros() as usize;
        let a = self.order.below[i] & mask;
        let c = self.order.above[i] & mask;
        if a == 0
            || c == 0
            || mask != (a | m | c)
            || bits(mask).any(|j| {
                let (before, after) = if a & (1 << j) != 0 {
                    (0, m | c)
                } else if c & (1 << j) != 0 {
                    (a | m, 0)
                } else {
                    (a, c)
                };
                (self.order.below[j] & mask, self.order.above[j] & mask) != (before, after)
            })
        {
            return Err("incomplete middle partition".into());
        }
        let count = 1 + [a, m, c]
            .iter()
            .map(|x| (1u128 << x.count_ones()) - 1)
            .sum::<u128>();
        let depth = (mask.count_ones() - a.count_ones().min(c.count_ones())) as usize;
        if (count, depth) != (node.count, node.depth) {
            return Err("incorrect middle costs".into());
        }
        Ok(())
    }

    // Check by actually flipping each bit, independently of the sweep.
    // Each legal first question needs a schedule with depth-1 other flips.
    pub(super) fn check_pair(&self, mask: u64, pair: [u64; 2], depth: usize) -> Result<(), String> {
        let valid =
            |x: u64| x & !mask == 0 && bits(x).all(|i| self.order.above[i] & mask & !x == 0);
        let mut covered = 0;
        for x in pair {
            if !valid(x) {
                return Err("invalid conditional schedule".into());
            }
            let flips = bits(mask)
                .filter(|&i| valid(x ^ (1 << i)))
                .fold(0u64, |m, i| m | (1 << i));
            for i in bits(mask) {
                if (flips & !(1 << i)).count_ones() as usize >= depth - 1 {
                    covered |= 1 << i;
                }
            }
        }
        if covered != mask {
            return Err("uncovered first question".into());
        }
        Ok(())
    }

    /// Root witnesses, as representative output indices and actual values.
    pub fn conditional_schedules(&self) -> Option<[Vec<(usize, i64)>; 2]> {
        let Step::Pair(_, pair) = self.nodes[&self.order.all].step else {
            return None;
        };
        Some(pair.map(|x| {
            bits(self.order.all)
                .map(|i| {
                    (
                        self.order.vertices[i] - 1,
                        self.lows[i] + i64::from(x & (1 << i) != 0),
                    )
                })
                .collect()
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bounds::{BoundsPlan, Difference, Slot::*};

    #[test]
    fn reject_uncovered_questions_and_wrong_middle() {
        let rule = |from, to| Difference {
            from,
            to,
            min: 0,
            max: 1,
        };
        let mut rules: Vec<_> = (0..8).map(|i| rule(Input(0), Output(i))).collect();
        for i in 0..6 {
            for j in (i / 2 + 1) * 2..(i / 2 + 2) * 2 {
                rules.push(rule(Output(i), Output(j)));
            }
        }
        let p = BoundsPlan::compile(1, 8, &rules).unwrap();
        let set = p
            .weighted_repair(&[0], &[])
            .unwrap()
            .optima(&p, &[0], &[])
            .unwrap()
            .unwrap();
        let tree = QuestionBook::default()
            .with_conditional_bounds()
            .recursive(&set, 0, 1)
            .unwrap()
            .unwrap();
        let root = tree.order.all;
        let Step::Pair(i, [x, _]) = tree.nodes[&root].step else {
            panic!()
        };
        let mut bad = tree.clone();
        bad.nodes.get_mut(&root).unwrap().step = Step::Pair(i, [x, x]);
        assert_eq!(bad.verify(&set, 0).unwrap_err(), "uncovered first question");
        bad.nodes.get_mut(&root).unwrap().step = Step::Pair(i, [x, 1]);
        assert_eq!(
            bad.verify(&set, 0).unwrap_err(),
            "invalid conditional schedule"
        );
        let mut bad = tree;
        let middle = bad
            .nodes
            .values_mut()
            .find(|n| matches!(n.step, Step::Middle(_)))
            .unwrap();
        middle.step = Step::Middle(0);
        assert_eq!(bad.verify(&set, 0).unwrap_err(), "invalid middle");
    }
}

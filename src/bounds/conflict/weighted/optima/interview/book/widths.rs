//! Alphabetic minimax search over the ordered cuts of a layered block.
use super::{Optima, QuestionBook, alternating::Layers};
use std::collections::BTreeSet;

#[derive(Debug, Clone)]
pub struct WidthInterview {
    layers: Layers,
    root: usize,
    // Internal nodes are indexed by the layer they ask. Left is high.
    children: Vec<[Option<usize>; 2]>,
    depth: usize,
}

struct Chunk {
    first: usize,
    root: Option<usize>,
    exponent: usize,
}

impl Chunk {
    fn join(self, right: Self, children: &mut [[Option<usize>; 2]]) -> Self {
        let pivot = right.first - 1;
        children[pivot] = [self.root, right.root];
        Self {
            first: self.first,
            root: Some(pivot),
            exponent: self.exponent.max(right.exponent) + 1,
        }
    }
}

impl Layers {
    fn costs(&self) -> impl Iterator<Item = usize> + '_ {
        let extra = |i: usize| self.0.get(i).map_or(0, |layer| layer.len() - 1);
        (0..=self.0.len()).map(move |i| extra(i) + i.checked_sub(1).map_or(0, extra))
    }
}

impl QuestionBook {
    /// Compile an optimal interview for arbitrary complete layer widths.
    /// No recursive search or bit-mask size limit. Unsupported blocks return None.
    pub fn by_width(
        &self,
        set: &Optima<'_>,
        block: usize,
    ) -> Result<Option<WidthInterview>, String> {
        self.compile_widths(set, block, false)
    }

    /// Also accept incomplete layers with a representative comparable
    /// to every reading in both adjacent layers. Missing edges can change
    /// the follow-ups but preserve the optimal worst-case depth.
    pub fn anchored(
        &self,
        set: &Optima<'_>,
        block: usize,
    ) -> Result<Option<WidthInterview>, String> {
        self.compile_widths(set, block, true)
    }

    fn compile_widths(
        &self,
        set: &Optima<'_>,
        block: usize,
        allow_missing: bool,
    ) -> Result<Option<WidthInterview>, String> {
        let Some(layers) = Layers::recognize(set, block, allow_missing)? else {
            return Ok(None);
        };
        let mut children = vec![[None; 2]; layers.0.len()];
        let mut stack: Vec<Chunk> = vec![];
        // Pack aligned blocks of size 2^cost from left to right. The
        // occupied prefix is a stack of decreasing powers of two.
        for (first, exponent) in layers.costs().enumerate() {
            while stack.last().is_some_and(|x| x.exponent < exponent) {
                let mut tail = stack.pop().unwrap();
                if stack.last().is_some_and(|x| x.exponent <= exponent) {
                    tail = stack.pop().unwrap().join(tail, &mut children);
                } else {
                    // Padding creates no question.
                    tail.exponent = exponent;
                }
                // Carry through any equal chunks created by padding.
                while stack.last().is_some_and(|x| x.exponent == tail.exponent) {
                    tail = stack.pop().unwrap().join(tail, &mut children);
                }
                stack.push(tail);
            }
            let mut leaf = Chunk {
                first,
                root: None,
                exponent,
            };
            while stack.last().is_some_and(|x| x.exponent == leaf.exponent) {
                leaf = stack.pop().unwrap().join(leaf, &mut children);
            }
            stack.push(leaf);
        }
        let mut tree = stack.pop().unwrap();
        while let Some(left) = stack.pop() {
            tree = left.join(tree, &mut children);
        }
        let plan = WidthInterview {
            layers,
            root: tree.root.unwrap(),
            children,
            depth: tree.exponent,
        };
        plan.check()?;
        Ok(Some(plan))
    }
}

impl WidthInterview {
    pub fn depth(&self) -> usize {
        self.depth
    }
    pub fn layer_count(&self) -> usize {
        self.children.len()
    }
    /// Remaining questions for each cut after its representatives are known.
    pub fn cut_costs(&self) -> Vec<usize> {
        self.layers.costs().collect()
    }
    pub fn next(&self, answers: &[i64]) -> Result<Option<(usize, [i64; 2])>, String> {
        let mut pivot = self.root;
        let mut previous: Option<usize> = None;
        self.layers.replay(answers, |l, _| {
            if let Some(old) = previous {
                pivot = self.children[old][usize::from(l > old)].expect("checked internal node");
            }
            previous = Some(pivot);
            pivot
        })
    }

    pub fn verify(&self, set: &Optima<'_>, block: usize) -> Result<(), String> {
        if Layers::recognize(set, block, true)?.as_ref() != Some(&self.layers) {
            return Err("different layer block".into());
        }
        self.check()
    }

    fn check(&self) -> Result<(), String> {
        // Independently compute the earliest aligned end as a sparse
        // binary integer. Rounding up and then advancing by one block
        // needs two additions if any smaller bit was set.
        let costs = self.cut_costs();
        let mut end = BTreeSet::new();
        for &cost in &costs {
            let round = end.first().is_some_and(|&bit| bit < cost);
            while end.first().is_some_and(|&bit| bit < cost) {
                end.pop_first();
            }
            for _ in 0..=usize::from(round) {
                let mut bit = cost;
                while end.remove(&bit) {
                    bit += 1;
                }
                end.insert(bit);
            }
        }
        let lower = end.last().unwrap() + usize::from(end.len() > 1);
        if lower != self.depth || self.children.len() + 1 != costs.len() {
            return Err("incorrect ordered capacity".into());
        }
        // Check every cut path, including the two endpoints.
        let mut stack = vec![(0, self.children.len(), Some(self.root), 0)];
        while let Some((l, r, node, d)) = stack.pop() {
            match node {
                None if l == r && d + costs[l] <= lower => (),
                Some(i) if l <= i && i < r => {
                    stack.push((l, i, self.children[i][0], d + 1));
                    stack.push((i + 1, r, self.children[i][1], d + 1));
                }
                _ => return Err("invalid ordered strategy".into()),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bounds::{BoundsPlan, Difference, Slot::*};
    #[test]
    fn reject_false_capacity_and_out_of_range_splits() {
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
        let mut plan = QuestionBook::default().by_width(&set, 0).unwrap().unwrap();
        // Eight slots by volume, but alignment needs more than eight.
        assert_eq!(plan.cut_costs(), [0, 0, 0, 1, 1, 0]);
        assert_eq!(plan.depth(), 4);
        plan.depth = 3;
        assert!(plan.verify(&set, 0).is_err());
        plan.depth = 4;
        plan.children[plan.root][0] = Some(plan.root);
        assert!(plan.verify(&set, 0).is_err());
    }
}

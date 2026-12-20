//! Exact minimax over induced suborders. Proper subsets have smaller
//! numeric masks, so a separate checker can replay the table in order.
use super::super::{Optima, Orders, QuestionBook};
use super::{Mode, Order, bits};
use std::collections::BTreeMap;
mod conditional;
mod rounds;
pub use rounds::LayerInterview;

#[derive(Debug, Clone, Copy)]
enum Step {
    Ask(usize),
    Product(u64),
    Layers(u64),
    Middle(u64),
    Pair(usize, [u64; 2]),
}

#[derive(Debug, Clone, Copy)]
struct Node {
    step: Step,
    count: u128,
    depth: usize,
}
type Table = BTreeMap<u64, Node>;

/// A checked strategy for one binary output block.
#[derive(Debug, Clone)]
pub struct QuestionTree {
    pub(super) order: Order,
    lows: Vec<i64>,
    nodes: Table,
    trials: usize,
}

impl Order {
    // A complete two-level order has either every lower bit low or
    // every upper bit high. The shared schedule belongs to both sets.
    fn layers(&self, mask: u64) -> Option<u64> {
        let lower = bits(mask)
            .filter(|&i| self.below[i] & mask == 0)
            .fold(0, |m, i| m | (1 << i));
        let upper = mask ^ lower;
        (upper != 0
            && bits(lower).all(|i| self.above[i] & mask == upper)
            && bits(upper).all(|i| self.below[i] & mask == lower))
        .then_some(lower)
    }
    fn children(&self, mask: u64, i: usize) -> [u64; 2] {
        let rest = mask & !(1 << i);
        [rest & !self.below[i], rest & !self.above[i]]
    }
    fn component(&self, mask: u64) -> u64 {
        let mut part = 1u64 << mask.trailing_zeros();
        let mut todo = part;
        while todo != 0 {
            let i = todo.trailing_zeros() as usize;
            todo &= todo - 1;
            let fresh = self.comparable(i) & mask & !part;
            part |= fresh;
            todo |= fresh;
        }
        part
    }
    fn search(
        &self,
        mask: u64,
        book: &QuestionBook,
        left: &mut usize,
        table: &mut Table,
    ) -> Option<(u128, usize)> {
        if mask == 0 {
            return Some((1, 0));
        }
        if let Some(node) = table.get(&mask) {
            return Some((node.count, node.depth));
        }
        let part = self.component(mask);
        let node = if book.conditional
            && let Some(node) = self.middle(mask)
        {
            node
        } else if (book.hard_cut || book.conditional)
            && let Some(lower) = self.layers(mask)
        {
            Node {
                step: Step::Layers(lower),
                count: (1u128 << lower.count_ones()) + (1u128 << (mask ^ lower).count_ones()) - 1,
                depth: mask.count_ones() as usize,
            }
        } else if part != mask {
            let (a, l) = self.search(part, book, left, table)?;
            let (b, r) = self.search(mask ^ part, book, left, table)?;
            Node {
                step: Step::Product(part),
                count: a * b,
                depth: l + r,
            }
        } else {
            let mut indices = bits(mask).collect::<Vec<_>>();
            indices.sort_by_key(|&i| {
                let a = (self.below[i] & mask).count_ones();
                let b = (self.above[i] & mask).count_ones();
                let learned =
                    book.mode == Mode::Learned && book.roles.contains(&self.role_in(i, mask));
                (
                    !learned,
                    std::cmp::Reverse(a.min(b)),
                    std::cmp::Reverse(a.max(b)),
                )
            });
            let mut best = None::<Node>;
            for i in indices {
                *left = left.checked_sub(1)?;
                let [low, high] = self.children(mask, i);
                let (a, l) = self.search(low, book, left, table)?;
                let (b, r) = self.search(high, book, left, table)?;
                let depth = 1 + l.max(r);
                if best.is_none_or(|v| depth < v.depth) {
                    best = Some(Node {
                        step: Step::Ask(i),
                        count: a + b,
                        depth,
                    });
                }
                if a + b > 1u128 << (depth - 1) {
                    break;
                }
                if book.conditional
                    && let Some(pair) = self.find_pair(mask, depth)
                {
                    best = Some(Node {
                        step: Step::Pair(i, pair),
                        count: a + b,
                        depth,
                    });
                    break;
                }
            }
            best?
        };
        table.insert(mask, node);
        Some((node.count, node.depth))
    }
}

fn target(set: &Optima<'_>, block: usize) -> Result<Option<(Order, Vec<i64>)>, String> {
    let blocks = set.blocks();
    let b = blocks.get(block).ok_or("unknown decision block")?;
    let Some(order) = Order::new(&Orders::new(set), &b.info) else {
        return Ok(None);
    };
    let y = set.values();
    let down = set.distances(&y, 0, true);
    let lows = order
        .vertices
        .iter()
        .map(|&i| i64::try_from(y[i] - down[i]).map_err(|_| "invalid binary window"))
        .collect::<Result<_, _>>()?;
    Ok(Some((order, lows)))
}

impl QuestionBook {
    /// Budget counts attempted pivots across all memoized suborders.
    /// `None` means unsupported or out of budget. Ordinary `plan` remains available.
    pub fn recursive(
        &self,
        set: &Optima<'_>,
        block: usize,
        budget: usize,
    ) -> Result<Option<QuestionTree>, String> {
        let Some((order, lows)) = target(set, block)? else {
            return Ok(None);
        };
        let mut nodes = Table::new();
        let mut left = budget;
        if order
            .search(order.all, self, &mut left, &mut nodes)
            .is_none()
        {
            return Ok(None);
        }
        let tree = QuestionTree {
            order,
            lows,
            nodes,
            trials: budget - left,
        };
        tree.check()?;
        Ok(Some(tree))
    }
}

impl QuestionTree {
    pub(in crate::bounds::conflict::weighted::optima::interview::book) fn has_hard_cut(
        &self,
    ) -> bool {
        if self.depth() < 3 || self.depth() != self.order.vertices.len() {
            return false;
        }
        // Follow the transcript on which no question can imply a second
        // answer, retaining the original incident edges even after a pivot.
        let mut answers = vec![];
        let mut high = 0u64;
        loop {
            let (output, values) = match self.next(&answers) {
                Ok(Some(q)) => q,
                Ok(None) => break,
                Err(_) => return false,
            };
            let Some(i) = self.order.index(output + 1) else {
                return false;
            };
            let bit = self.order.below[i] != 0;
            if bit {
                high |= 1 << i;
            }
            answers.push(values[usize::from(bit)]);
        }
        if answers.len() != self.depth() {
            return false;
        }
        // Check the entire neighborhood, independent of the stored search.
        bits(self.order.all).all(|i| {
            let changed = high ^ (1 << i);
            bits(changed).all(|j| self.order.above[j] & !changed == 0)
        })
    }
    pub fn depth(&self) -> usize {
        self.nodes[&self.order.all].depth
    }
    pub fn schedules(&self) -> u128 {
        self.nodes[&self.order.all].count
    }
    pub fn pivots_checked(&self) -> usize {
        self.trials
    }
    pub fn states(&self) -> usize {
        self.nodes.len()
    }

    /// Rebuild the target order and check the proof without repeating search.
    pub fn verify(&self, set: &Optima<'_>, block: usize) -> Result<(), String> {
        let Some((order, lows)) = target(set, block)? else {
            return Err("unsupported block".into());
        };
        if order != self.order || lows != self.lows {
            return Err("different decision block".into());
        }
        self.check()
    }
    fn check(&self) -> Result<(), String> {
        let get = |m| {
            if m == 0 {
                Some((1u128, 0usize))
            } else {
                self.nodes.get(&m).map(|v| (v.count, v.depth))
            }
        };
        for (&mask, v) in &self.nodes {
            if mask == 0 || mask & !self.order.all != 0 {
                return Err("invalid suborder".into());
            }
            let candidate = |i| {
                let [lo, hi] = self.order.children(mask, i);
                let (a, l) = get(lo)?;
                let (b, r) = get(hi)?;
                Some((a + b, 1 + l.max(r)))
            };
            match v.step {
                Step::Middle(m) => {
                    self.check_middle(mask, m, v)?;
                }
                Step::Layers(a) => {
                    let b = mask ^ a;
                    if a == 0
                        || b == 0
                        || a & mask != a
                        || bits(a).any(|i| self.order.above[i] & mask != b)
                        || bits(b).any(|i| self.order.below[i] & mask != a)
                        || v.depth != mask.count_ones() as usize
                        || v.count != (1u128 << a.count_ones()) + (1u128 << b.count_ones()) - 1
                    {
                        return Err("invalid layer certificate".into());
                    }
                }
                Step::Product(a) => {
                    if a == 0
                        || a == mask
                        || a & mask != a
                        || bits(a).any(|i| self.order.comparable(i) & (mask ^ a) != 0)
                    {
                        return Err("invalid independent split".into());
                    }
                    let (x, l) = get(a).ok_or("missing left factor")?;
                    let (y, r) = get(mask ^ a).ok_or("missing right factor")?;
                    if (v.count, v.depth) != (x * y, l + r) {
                        return Err("incorrect product".into());
                    }
                }
                Step::Ask(i) | Step::Pair(i, _) => {
                    if i >= 64 || mask & (1 << i) == 0 || candidate(i) != Some((v.count, v.depth)) {
                        return Err("invalid question proof".into());
                    }
                    if let Step::Pair(_, pair) = v.step {
                        self.check_pair(mask, pair, v.depth)?;
                    } else if v.count <= 1u128 << (v.depth - 1) {
                        for j in bits(mask) {
                            let (count, depth) = candidate(j).ok_or("missing alternative")?;
                            if count != v.count || depth < v.depth {
                                return Err("unsupported lower bound".into());
                            }
                        }
                    }
                }
            }
        }
        self.nodes.get(&self.order.all).ok_or("missing root")?;
        Ok(())
    }

    /// Return the next output index and its two possible values given the
    /// ordered answers so far. This traverses stored nodes without search.
    pub fn next(&self, answers: &[i64]) -> Result<Option<(usize, [i64; 2])>, String> {
        // A compressed layer node keeps its lower mask while walking
        // subsequent questions. Other nodes return to the stored table.
        let mut pending = vec![(self.order.all, None)];
        let mut given = answers.iter();
        while let Some((mask, layer)) = pending.pop() {
            if mask == 0 {
                continue;
            }
            let step = layer
                .map(Step::Layers)
                .unwrap_or_else(|| self.nodes[&mask].step);
            let (i, layer) = match step {
                Step::Layers(lower) | Step::Middle(lower) => {
                    let choices = if mask & lower != 0 {
                        mask & lower
                    } else {
                        mask
                    };
                    (choices.trailing_zeros() as usize, Some(lower))
                }
                Step::Product(a) => {
                    pending.push((mask ^ a, None));
                    pending.push((a, None));
                    continue;
                }
                Step::Ask(i) | Step::Pair(i, _) => (i, None),
            };
            let low = self.lows[i];
            let Some(&answer) = given.next() else {
                return Ok(Some((self.order.vertices[i] - 1, [low, low + 1])));
            };
            if answer != low && answer != low + 1 {
                return Err("answer outside binary window".into());
            }
            pending.push((
                self.order.children(mask, i)[usize::from(answer != low)],
                layer,
            ));
        }
        if given.next().is_some() {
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
    fn reject_missing_evidence_and_false_factorization() {
        let mut rules: Vec<_> = (0..6)
            .map(|i| Difference {
                from: Input(0),
                to: Output(i),
                min: 0,
                max: 1,
            })
            .collect();
        for i in 0..3 {
            for j in 3..6 {
                rules.push(Difference {
                    from: Output(i),
                    to: Output(j),
                    min: 0,
                    max: 1,
                });
            }
        }
        let p = BoundsPlan::compile(1, 6, &rules).unwrap();
        let set = p
            .weighted_repair(&[0], &[])
            .unwrap()
            .optima(&p, &[0], &[])
            .unwrap()
            .unwrap();
        let t = QuestionBook::default()
            .recursive(&set, 0, 1000)
            .unwrap()
            .unwrap();
        let root = t.order.all;
        let mut trained = QuestionBook::default();
        assert!(trained.learn_hard_case(&t));
        let compact = trained.recursive(&set, 0, 0).unwrap().unwrap();
        let mut bad = compact.clone();
        bad.nodes.get_mut(&root).unwrap().step = Step::Layers(3);
        assert!(bad.verify(&set, 0).is_err());
        let mut bad = compact.clone();
        bad.nodes.get_mut(&root).unwrap().count += 1;
        assert!(bad.verify(&set, 0).is_err());
        let partial = BoundsPlan::compile(1, 6, &rules[..rules.len() - 1]).unwrap();
        let partial_set = partial
            .weighted_repair(&[0], &[])
            .unwrap()
            .optima(&partial, &[0], &[])
            .unwrap()
            .unwrap();
        let mut forged = compact;
        forged.order = target(&partial_set, 0).unwrap().unwrap().0;
        assert!(forged.verify(&partial_set, 0).is_err());
        let Step::Ask(i) = t.nodes[&root].step else {
            panic!()
        };
        // Keep the winning move and both its children. The lower bound
        // still needs the competing moves when counting is inconclusive.
        let mut bad = t.clone();
        let other = (i + 1) % 3;
        let child = t.order.children(root, other)[0];
        assert!(!t.order.children(root, i).contains(&child));
        assert!(bad.nodes.remove(&child).is_some());
        assert!(bad.verify(&set, 0).is_err());
        let mut bad = t.clone();
        bad.nodes.get_mut(&root).unwrap().step = Step::Product(7);
        assert!(bad.verify(&set, 0).is_err());
        let mut bad = t.clone();
        bad.nodes.get_mut(&root).unwrap().depth -= 1;
        assert!(bad.verify(&set, 0).is_err());
    }
}

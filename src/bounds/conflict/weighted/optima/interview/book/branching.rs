//! A binary pivot whose two answers each leave a product of chains.
use super::{Choice, DecisionBlock, Orders};
use std::collections::BTreeSet;
mod conjecture;
mod recursive;
pub use conjecture::{Boundary, CutChallenge, CutFormula};
pub use recursive::{LayerInterview, QuestionTree};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Mode {
    #[default]
    Learned,
    Balanced,
    All,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Separator {
    pub output: usize,
    /// Counts and sufficient follow-up depths for low and high answers.
    pub counts: [u128; 2],
    pub remaining: [usize; 2],
}
impl Separator {
    pub fn depth(&self) -> usize {
        1 + self.remaining[0].max(self.remaining[1])
    }
}

// Strict transitive closures on at most 64 movable components.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Order {
    vertices: Vec<usize>,
    below: Vec<u64>,
    above: Vec<u64>,
    all: u64,
}

fn bits(mut mask: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        if mask == 0 {
            return None;
        }
        let i = mask.trailing_zeros() as usize;
        mask &= mask - 1;
        Some(i)
    })
}

impl Order {
    pub(super) fn new(orders: &Orders, b: &DecisionBlock) -> Option<Self> {
        // A changing edit might expose more than a single binary output.
        // Keep the counting lower bound restricted to output questions.
        if b.spanning.len() > 64 {
            return None;
        }
        let mut vertices = BTreeSet::new();
        for &c in &b.choices {
            let Choice::Output(i) = c else { return None };
            if !orders.binary[i + 1] {
                return None;
            }
            vertices.insert(orders.component[i + 1]);
        }
        let vertices: Vec<_> = vertices.into_iter().collect();
        let n = vertices.len();
        if n != b.spanning.len() || n == 0 {
            return None;
        }
        let mut above = vec![0u64; n];
        for (i, &v) in vertices.iter().enumerate() {
            for next in &orders.successors[v] {
                above[i] |= 1 << vertices.binary_search(next).ok()?;
            }
        }
        for k in 0..n {
            let successors = above[k];
            for row in &mut above {
                if *row & (1 << k) != 0 {
                    *row |= successors;
                }
            }
        }
        let mut below = vec![0u64; n];
        for (i, &row) in above.iter().enumerate() {
            if row & (1 << i) != 0 {
                return None;
            }
            for j in bits(row) {
                below[j] |= 1 << i;
            }
        }
        Some(Self {
            vertices,
            below,
            above,
            all: u64::MAX >> (64 - n),
        })
    }
    pub(super) fn index(&self, v: usize) -> Option<usize> {
        self.vertices.binary_search(&v).ok()
    }
    pub(super) fn role(&self, i: usize) -> (u8, u8) {
        self.role_in(i, self.all)
    }
    fn role_in(&self, i: usize, free: u64) -> (u8, u8) {
        let degree = |side: &[u64]| {
            let direct = bits(side[i] & free).fold(side[i] & free, |m, j| m & !side[j]);
            direct.count_ones().min(2) as u8
        };
        let (a, b) = (degree(&self.below), degree(&self.above));
        (a.min(b), a.max(b))
    }
    pub(super) fn candidates(&self, mode: Mode, roles: &[(u8, u8)]) -> Vec<usize> {
        let indices = 0..self.vertices.len();
        match mode {
            Mode::All => indices.collect(),
            Mode::Learned => indices.filter(|&i| roles.contains(&self.role(i))).collect(),
            Mode::Balanced => indices
                .min_by_key(|&i| {
                    let (a, b) = (self.below[i].count_ones(), self.above[i].count_ones());
                    (std::cmp::Reverse(a.min(b)), std::cmp::Reverse(a.max(b)))
                })
                .into_iter()
                .collect(),
        }
    }
    fn comparable(&self, i: usize) -> u64 {
        self.below[i] | self.above[i] | (1 << i)
    }

    // A disjoint union of chains has a comparability graph consisting
    // of isolated cliques. Check equality of all closed neighborhoods.
    fn product(&self, mut free: u64) -> Option<(u128, usize)> {
        let mut count = 1u128;
        let mut depth = 0;
        while free != 0 {
            let chain = self.comparable(free.trailing_zeros() as usize) & free;
            if bits(chain).any(|j| self.comparable(j) & free != chain) {
                return None;
            }
            let n = chain.count_ones();
            count *= u128::from(n + 1);
            depth += n.ilog2() as usize + 1;
            free &= !chain;
        }
        Some((count, depth))
    }

    pub(super) fn certify(&self, i: usize) -> Option<Separator> {
        let others = self.all & !(1 << i);
        let (a, lo) = self.product(others & !self.below[i])?;
        let (b, hi) = self.product(others & !self.above[i])?;
        let proof = Separator {
            output: self.vertices[i] - 1,
            counts: [a, b],
            remaining: [lo, hi],
        };
        let lower = (a + b - 1).ilog2() as usize + 1;
        (proof.depth() == lower).then_some(proof)
    }
}

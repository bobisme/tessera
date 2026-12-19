//! Compile a linear chain into a polynomial in the forward shift E.
//! Multiplying by (1-E)^d can make a dense polynomial sparse. Recover
//! the output with d suffix scans, starting at the zero-extended tail.
use super::{Graph, Op, Workload, stages::Stage};
use Stage::{Lag, Window};
mod evidence;
pub(super) use evidence::export_rolling;
mod regions;
pub(super) use regions::Regions;
#[cfg(test)]
mod trial;

#[test]
fn all_sparse_depths_agree_with_rolling() {
    for d in 1..=6 {
        let p = Plans::linear(vec![Window(31); d]).unwrap();
        let xs = (0..1024).map(|i| i * 47 % 331 - 165).collect::<Vec<_>>();
        let mut result = xs.clone();
        p.roll(&mut result);
        let candidate = p.sparse(xs.len()).unwrap();
        assert_eq!(candidate.order, d);
        assert_eq!(candidate.narrow(&xs, result.len()), result);
    }
}

const MAX_ORDER: usize = 6;

#[derive(Debug)]
pub(super) struct Candidate {
    pub order: usize,
    pub taps: Vec<(usize, i64)>,
}

pub(super) struct Plans {
    pub stages: Vec<Stage>,
    pub candidates: Vec<Candidate>,
    pub shrink: usize,
    limit: u64,
    scale: u64,
}

pub(super) struct Index<'a> {
    plan: &'a Candidate,
    rows: Vec<i128>,
    len: usize,
}

impl Index<'_> {
    pub fn shape(&self) -> (usize, usize) {
        (self.plan.order, self.plan.taps.len())
    }
    pub fn values(&self) -> Vec<i64> {
        self.plan.decode(self.len, self.rows.iter().copied())
    }
    // Input j occurs in row j-k with multiplier c, once for each tap (k,c).
    pub fn change(&mut self, j: usize, old: i64, new: i64) {
        let delta = new as i128 - old as i128;
        for &(k, c) in &self.plan.taps {
            if let Some(i) = j.checked_sub(k)
                && let Some(row) = self.rows.get_mut(i)
            {
                *row += delta * c as i128;
            }
        }
    }
}

impl Plans {
    pub fn derive(g: &Graph) -> Option<Self> {
        let [(_, slot)] = g.outputs.as_slice() else {
            return None;
        };
        if *slot != g.nodes.len() || !(1..=32).contains(slot) {
            return None;
        }
        let stages = g
            .nodes
            .iter()
            .enumerate()
            .map(|(i, node)| match node.op {
                Op::Stage(s @ (Window(_) | Lag(_))) if node.source == i => Some(s),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;
        Self::linear(stages)
    }

    fn linear(stages: Vec<Stage>) -> Option<Self> {
        let mut kernel = vec![1i64];
        let mut scale = 1u64;
        for &s in &stages {
            let (extra, factor) = match s {
                Window(w) => (w.checked_sub(1)?, w),
                Lag(k) => (k, 2),
                _ => unreachable!(),
            };
            let len = kernel.len().checked_add(extra)?;
            if len > 4096 {
                return None;
            }
            scale = scale.checked_mul(factor as u64)?;
            if scale > i64::MAX as u64 {
                return None;
            }
            let mut next = vec![0; len];
            match s {
                Window(w) => {
                    let mut acc = 0;
                    for (j, c) in next.iter_mut().enumerate() {
                        if j >= w {
                            acc -= kernel[j - w];
                        }
                        acc += kernel.get(j).copied().unwrap_or(0);
                        *c = acc;
                    }
                }
                Lag(k) => {
                    for (j, c) in kernel.iter().enumerate() {
                        next[j] -= c;
                        next[j + k] += c;
                    }
                }
                _ => unreachable!(),
            }
            kernel = next;
        }
        let shrink = kernel.len() - 1;
        let expected = evidence::response(&stages, shrink);
        let mut candidates = vec![];
        for order in 0..=MAX_ORDER {
            let taps = kernel
                .iter()
                .copied()
                .enumerate()
                .filter(|&(_, c)| c != 0)
                .collect();
            let candidate = Candidate { order, taps };
            if candidate.valid(&expected) {
                candidates.push(candidate);
            }
            if scale > (i64::MAX as u64 >> (order + 1)) {
                break;
            }
            kernel.push(0);
            for i in (1..kernel.len()).rev() {
                kernel[i] -= kernel[i - 1];
            }
        }
        if candidates.is_empty() {
            return None;
        }
        Some(Self {
            stages,
            candidates,
            shrink,
            limit: i64::MAX as u64 / scale,
            scale,
        })
    }

    // The product bounds every original partial sum, even outside the
    // final valid region. Differencing costs at most another 2^6 in i128.
    pub fn admits(&self, x: i64) -> bool {
        x.unsigned_abs() <= self.limit
    }

    fn direct_cost(&self, n: usize) -> u128 {
        let mut len = n;
        let mut direct = 0u128;
        for &s in &self.stages {
            let (loss, work) = match s {
                Window(w) => (w - 1, w),
                Lag(k) => (k, 1),
                _ => unreachable!(),
            };
            len = len.saturating_sub(loss);
            direct += len as u128 * work as u128;
        }
        direct
    }

    pub fn sparse(&self, n: usize) -> Option<&Candidate> {
        let len = n.saturating_sub(self.shrink);
        self.candidates
            .iter()
            .min_by_key(|c| c.cost(n, len))
            .filter(|c| c.cost(n, len) < self.direct_cost(n))
    }

    pub fn index(&self, xs: &[i64], h: Workload) -> Option<Index<'_>> {
        let n = xs.len();
        let len = n.saturating_sub(self.shrink);
        if len == 0 || h.reads == 0 {
            return None;
        }
        let rebuild = self.cost(n);
        let baseline = rebuild.saturating_mul(h.reads as u128 + h.edits as u128);
        let cost = |c: &Candidate| {
            let rows = c.rows(n, len) as u128;
            let setup = n as u128 + rows * 2 * c.taps.len() as u128;
            let edits = h.edits as u128 * 2 * c.taps.len() as u128;
            let reads = (rows * (1 + c.order) as u128).saturating_mul(h.reads as u128);
            (setup + edits).saturating_add(reads)
        };
        let plan = self
            .candidates
            .iter()
            .filter(|c| c.rows(n, len) <= h.bytes / size_of::<i128>())
            .min_by_key(|c| cost(c))?;
        if cost(plan) >= baseline || !xs.iter().all(|&x| self.admits(x)) {
            return None;
        }
        let rows = (0..plan.rows(n, len)).map(|i| plan.dot(xs, i)).collect();
        Some(Index { plan, rows, len })
    }

    pub fn run(&self, xs: &[i64]) -> Option<Vec<i64>> {
        if self.cost(xs.len()) >= self.direct_cost(xs.len()) {
            return None;
        }
        self.apply(xs.to_vec(), &mut None)
    }
    fn apply(&self, mut input: Vec<i64>, bound: &mut Option<u64>) -> Option<Vec<i64>> {
        let xs = &input;
        let len = xs.len().saturating_sub(self.shrink);
        let magnitude = bound
            .filter(|&m| m <= self.limit)
            .unwrap_or_else(|| xs.iter().map(|x| x.unsigned_abs()).max().unwrap_or(0));
        if magnitude > self.limit {
            return None;
        }
        *bound = Some(magnitude * self.scale);
        let Some(c) = self.chosen_sparse(xs.len()) else {
            self.roll(&mut input);
            return Some(input);
        };
        // Each difference at most doubles the L1 norm. Every scan undoes
        // one difference, so the same bound covers its complete suffixes.
        if magnitude <= self.limit >> c.order {
            return Some(c.narrow(xs, len));
        }
        Some(c.decode(len, (0..c.rows(xs.len(), len)).map(|i| c.dot(xs, i))))
    }
}

impl Candidate {
    fn narrow(&self, xs: &[i64], len: usize) -> Vec<i64> {
        if len == 0 {
            return vec![];
        }
        let mut out = vec![0; self.rows(xs.len(), len)];
        // Traverse contiguous slices per tap so the compiler can vectorize
        // the products independently of the suffix dependencies.
        for &(offset, c) in &self.taps {
            let Some(src) = xs.get(offset..) else { break };
            for (v, &x) in out.iter_mut().zip(src) {
                *v += c * x;
            }
        }
        fn scans<const D: usize>(out: &mut [i64]) {
            let mut sums = [0; D];
            for v in out.iter_mut().rev() {
                let mut value = *v;
                for sum in &mut sums {
                    *sum += value;
                    value = *sum;
                }
                *v = value;
            }
        }
        match self.order {
            0 => {}
            1 => scans::<1>(&mut out),
            2 => scans::<2>(&mut out),
            3 => scans::<3>(&mut out),
            4 => scans::<4>(&mut out),
            5 => scans::<5>(&mut out),
            6 => scans::<6>(&mut out),
            _ => unreachable!(),
        }
        out.truncate(len);
        out
    }
    pub fn rows(&self, n: usize, len: usize) -> usize {
        if self.order == 0 { len } else { n }
    }
    fn cost(&self, n: usize, len: usize) -> u128 {
        n as u128 + self.rows(n, len) as u128 * (self.taps.len() * 2 + self.order) as u128
    }
    pub fn dot(&self, xs: &[i64], i: usize) -> i128 {
        self.taps
            .iter()
            .take_while(|&&(k, _)| k < xs.len() - i)
            .map(|&(k, c)| xs[i + k] as i128 * c as i128)
            .sum()
    }
    pub fn decode(
        &self,
        len: usize,
        rows: impl DoubleEndedIterator<Item = i128> + ExactSizeIterator,
    ) -> Vec<i64> {
        let mut sums = [0i128; MAX_ORDER];
        let mut out = vec![0; len];
        for (i, mut value) in rows.enumerate().rev() {
            for sum in &mut sums[..self.order] {
                *sum += value;
                value = *sum;
            }
            if i < len {
                out[i] = i64::try_from(value).expect("guarded linear output");
            }
        }
        out
    }
}

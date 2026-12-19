//! Spike 24. Reuse the same ordered merge tree for different summaries.
//! `rustc --edition 2024 --test performance/summaries.rs -o target/summaries`
use std::collections::BTreeMap;

trait Summary: Clone + Default + PartialEq + std::fmt::Debug {
    type Item: Copy;
    fn leaf(x: Self::Item) -> Self;
    fn join(&self, rhs: &Self) -> Self;
}
struct Tree<S> {
    base: usize,
    nodes: Vec<S>,
}
impl<S: Summary> Tree<S> {
    fn new(xs: &[S::Item]) -> Self {
        let base = xs.len().next_power_of_two();
        let mut nodes = vec![S::default(); base * 2];
        for (slot, &x) in nodes[base..].iter_mut().zip(xs) {
            *slot = S::leaf(x);
        }
        for i in (1..base).rev() {
            nodes[i] = nodes[i * 2].join(&nodes[i * 2 + 1]);
        }
        Self { base, nodes }
    }
    fn edit(&mut self, index: usize, x: S::Item) {
        let mut i = index + self.base;
        self.nodes[i] = S::leaf(x);
        while i > 1 {
            i /= 2;
            self.nodes[i] = self.nodes[2 * i].join(&self.nodes[2 * i + 1]);
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Buckets {
    // Insertion order determines ties. Store it separately from the aggregates.
    order: Vec<u8>,
    groups: BTreeMap<u8, (usize, i64)>,
}
impl Summary for Buckets {
    type Item = (u8, i32);
    fn leaf((k, v): Self::Item) -> Self {
        Self {
            order: vec![k],
            groups: BTreeMap::from([(k, (1, v as i64))]),
        }
    }
    fn join(&self, r: &Self) -> Self {
        let mut out = self.clone();
        for &k in &r.order {
            if !out.groups.contains_key(&k) {
                out.order.push(k);
            }
            let (count, sum) = out.groups.entry(k).or_default();
            *count += r.groups[&k].0;
            *sum += r.groups[&k].1;
        }
        out
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Brackets {
    net: i64,
    low: i64,
}
impl Summary for Brackets {
    type Item = bool;
    fn leaf(open: bool) -> Self {
        let net = if open { 1 } else { -1 };
        Self {
            net,
            low: net.min(0),
        }
    }
    fn join(&self, r: &Self) -> Self {
        Self {
            net: self.net + r.net,
            low: self.low.min(self.net + r.low),
        }
    }
}

// Nonempty paths among eight vertices; a path may alternate between
// edges from opposite halves, so bitwise union alone is insufficient.
#[derive(Clone, Debug, Default, PartialEq)]
struct Reach([u8; 8]);
impl Summary for Reach {
    type Item = (usize, usize);
    fn leaf((a, b): Self::Item) -> Self {
        let mut r = Self::default();
        r.0[a] = 1 << b;
        r
    }
    fn join(&self, r: &Self) -> Self {
        let mut rows = self.0;
        for (x, y) in rows.iter_mut().zip(r.0) {
            *x |= y
        }
        for k in 0..8 {
            let paths = rows[k];
            for row in &mut rows {
                if *row & (1 << k) != 0 {
                    *row |= paths;
                }
            }
        }
        Self(rows)
    }
}

fn check<S: Summary>(item: impl Fn(usize) -> S::Item, reference: impl Fn(&[S::Item]) -> S) {
    for n in 0..33 {
        let mut xs: Vec<_> = (0..n).map(&item).collect();
        let mut tree = Tree::<S>::new(&xs);
        assert_eq!(tree.nodes[1], reference(&xs));
        for i in 0..n * 2 {
            let at = (i * 17 + i / 3) % n;
            xs[at] = item(i + 103);
            tree.edit(at, xs[at]);
            assert_eq!(tree.nodes[1], reference(&xs));
        }
    }
}
#[test]
fn frequencies_and_groups() {
    check::<Buckets>(
        |i| ((i % 7) as u8, i as i32 % 17 - 8),
        |xs| {
            let mut out = Buckets::default();
            for &(k, v) in xs {
                if !out.order.contains(&k) {
                    out.order.push(k);
                }
                let e = out.groups.entry(k).or_default();
                e.0 += 1;
                e.1 += v as i64;
            }
            out
        },
    );
    let summarize = |xs: &[u8]| {
        Tree::<Buckets>::new(&xs.iter().map(|&k| (k, 1)).collect::<Vec<_>>()).nodes[1].clone()
    };
    // Same summary and same deletion, but the remaining tie order differs.
    assert_eq!(summarize(&[1, 2, 1]), summarize(&[1, 1, 2]));
    assert_ne!(summarize(&[2, 1]), summarize(&[1, 2]));
}
#[test]
fn brackets() {
    check::<Brackets>(
        |i| i.wrapping_mul(37) % 13 < 7,
        |xs| {
            let mut s = Brackets::default();
            for &open in xs {
                s.net += if open { 1 } else { -1 };
                s.low = s.low.min(s.net);
            }
            s
        },
    );
    let close = Brackets::leaf(false);
    let open = Brackets::leaf(true);
    assert_ne!(open.join(&close), close.join(&open));
}
#[test]
fn graph() {
    check::<Reach>(
        |i| ((i * 5 + i / 7) % 8, (i * 3 + i / 4 + 1) % 8),
        |edges| {
            let mut out = Reach::default();
            for start in 0..8 {
                let mut todo = vec![start];
                while let Some(v) = todo.pop() {
                    for &(a, b) in edges {
                        if a == v && out.0[start] & (1 << b) == 0 {
                            out.0[start] |= 1 << b;
                            todo.push(b);
                        }
                    }
                }
            }
            out
        },
    );
    let a = Reach::leaf((0, 1));
    let b = Reach::leaf((1, 2));
    let c = Reach::leaf((0, 2));
    assert_eq!(a.join(&b), a.join(&b).join(&c));
    assert_ne!(b, b.join(&c)); // deleting a cannot use the closure alone
}

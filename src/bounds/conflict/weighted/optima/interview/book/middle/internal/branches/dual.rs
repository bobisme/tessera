//! A global reversal followed by bit complementation exchanges answer
//! branches. Only their maximum is used when comparing first questions.
use super::{Graph, Swaps};
use std::collections::BTreeMap;

impl Swaps {
    pub(super) fn dual(&mut self, g: &Graph) {
        let n = g.outputs.len();
        // A common layout for symmetric layers. Always check the edges.
        let reverse: Vec<_> = (0..n).rev().collect();
        if self.accept_permutation(g, &reverse, true) {
            return;
        }
        if let Some(image) = propose(g) {
            self.accept_permutation(g, &image, true);
        }
    }
}

// Pair internal readings before the extremes. Propagate forced pairs
// through opposite neighborhoods. Leave ambiguous hubs for later seeds
// so that independent rings sharing a hub can reverse separately.
fn propose(g: &Graph) -> Option<Vec<usize>> {
    let n = g.outputs.len();
    let degree = |i: usize| (g.before[i].len(), g.after[i].len());
    let mut available = BTreeMap::<_, Vec<usize>>::new();
    for i in (0..n).rev() {
        available.entry(degree(i)).or_default().push(i);
    }
    for (&(a, b), group) in &available {
        if available.get(&(b, a))?.len() != group.len() {
            return None;
        }
    }
    let mut image = vec![n; n];
    let mut pending = Vec::new();
    for i in (0..n)
        .filter(|&i| g.middle(i))
        .chain((0..n).filter(|&i| !g.middle(i)))
    {
        if image[i] != n {
            continue;
        }
        let (a, b) = degree(i);
        let pool = available.get_mut(&(b, a))?;
        let j = loop {
            let j = pool.pop()?;
            if image[j] == n {
                break j;
            }
        };
        pending.push((i, j));
        while let Some((u, v)) = pending.pop() {
            if image[u] == v {
                continue;
            }
            if image[u] != n || image[v] != n || degree(u) != (g.after[v].len(), g.before[v].len())
            {
                return None;
            }
            image[u] = v;
            image[v] = u;
            for (left, right) in [(&g.before[u], &g.after[v]), (&g.after[u], &g.before[v])] {
                let mut l = left.iter().copied().filter(|&x| image[x] == n);
                let mut r = right.iter().copied().filter(|&x| image[x] == n);
                if let (Some(x), Some(y)) = (l.next(), r.next())
                    && l.next().is_none()
                    && r.next().is_none()
                {
                    pending.push((x, y));
                }
            }
        }
    }
    Some(image)
}

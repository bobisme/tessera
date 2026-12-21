//! Propose automorphisms by extending a pivot correspondence across
//! incoming and outgoing neighborhoods. Only checked bijections count.
use super::{Graph, Swaps};
use std::collections::BTreeMap;

impl Swaps {
    pub(super) fn accept_permutation(&mut self, g: &Graph, image: &[usize], reverse: bool) -> bool {
        let n = g.outputs.len();
        if image.len() != n {
            return false;
        }
        let mut used = vec![false; n];
        for &j in image {
            if j >= n || std::mem::replace(&mut used[j], true) {
                return false;
            }
        }
        // A bijection induces an injection on directed edges. Equal edge
        // counts make inclusion sufficient, also for the reversed graph.
        let target = if reverse { &g.before } else { &g.after };
        for (i, edges) in g.after.iter().enumerate() {
            if edges
                .iter()
                .any(|&j| target[image[i]].binary_search(&image[j]).is_err())
            {
                return false;
            }
        }
        for (i, &j) in image.iter().enumerate() {
            let a = self.root(i);
            let b = self.root(j);
            self.parent[a] = b;
        }
        true
    }

    pub(super) fn cyclic(&mut self, g: &Graph, peeled: &[bool]) {
        // Two rounds of local refinement prune implausible seeds. Equal
        // colors never justify skipping a pivot on their own.
        let n = g.outputs.len();
        let degrees: Vec<_> = (0..n)
            .map(|i| (g.before[i].len(), g.after[i].len()))
            .collect();
        let profile = |edges: &[usize]| {
            let mut p: Vec<_> = edges.iter().map(|&j| degrees[j]).collect();
            p.sort_unstable();
            p
        };
        let mut ids = BTreeMap::new();
        let colors: Vec<_> = (0..n)
            .map(|i| {
                let next = ids.len();
                *ids.entry((profile(&g.before[i]), profile(&g.after[i])))
                    .or_insert(next)
            })
            .collect();
        let mut seeds = BTreeMap::new();
        // Limit speculative work independently of the exact state budget.
        // A miss leaves the previous classes intact.
        let size = n + g.after.iter().map(Vec::len).sum::<usize>();
        let mut attempts = (200_000 / size.max(1)).min(256);
        for (i, &color) in colors.iter().enumerate() {
            if peeled[i] || !g.middle(i) {
                continue;
            }
            let Some(a) = seeds.insert(color, i) else {
                continue;
            };
            if self.root(a) == self.root(i) {
                continue;
            }
            for keep_common in [true, false] {
                if attempts == 0 {
                    return;
                }
                attempts -= 1;
                if let Some(image) = extend(g, &colors, a, i, keep_common)
                    && self.accept_permutation(g, &image, false)
                {
                    break;
                }
            }
        }
    }
}

// Propagate a partial map in both directions. A tie is tried with shared
// neighbors fixed first, then in index order. No backtracking is needed
// for soundness: failure simply means we keep separate candidates.
fn extend(
    g: &Graph,
    colors: &[usize],
    a: usize,
    b: usize,
    keep_common: bool,
) -> Option<Vec<usize>> {
    let n = colors.len();
    let mut image = vec![n; n];
    let mut inverse = vec![n; n];
    image[a] = b;
    inverse[b] = a;
    let mut queue = vec![a];
    if keep_common {
        image[b] = a;
        inverse[a] = b;
        queue.push(b);
    }
    let mut cursor = 0;
    let mut left = vec![];
    let mut right = vec![];
    while cursor < queue.len() {
        let i = queue[cursor];
        let j = image[i];
        cursor += 1;
        for edges in [&g.before, &g.after] {
            left.clear();
            right.clear();
            for &u in &edges[i] {
                if image[u] != n {
                    edges[j].binary_search(&image[u]).ok()?;
                } else if keep_common && inverse[u] == n && edges[j].binary_search(&u).is_ok() {
                    image[u] = u;
                    inverse[u] = u;
                    // Defer fixed hubs to the final edge check: pairing
                    // their neighbors now can preempt the ring traversal.
                } else {
                    left.push((colors[u], u));
                }
            }
            right.extend(
                edges[j]
                    .iter()
                    .filter(|&&v| inverse[v] == n)
                    .map(|&v| (colors[v], v)),
            );
            if left.len() != right.len() {
                return None;
            }
            left.sort_unstable();
            right.sort_unstable();
            for (&(cu, u), &(cv, v)) in left.iter().zip(&right) {
                if cu != cv {
                    return None;
                }
                image[u] = v;
                inverse[v] = u;
                queue.push(u);
            }
        }
    }
    // Unvisited vertices are proposed as fixed points.
    for (i, j) in image.iter_mut().enumerate() {
        if *j == n {
            *j = i;
        }
    }
    Some(image)
}

#[test]
fn rotations_need_bijections_and_directed_edges() {
    let mut g = Graph {
        outputs: (0..6).map(|i| (i, 0)).collect(),
        before: vec![vec![]; 6],
        after: vec![vec![]; 6],
    };
    for i in 0..3 {
        for j in [i + 3, (i + 1) % 3 + 3] {
            g.before[j].push(i);
            g.after[i].push(j);
        }
        g.after[i].sort_unstable();
    }
    let mut s = Swaps {
        parent: g.all(),
        image: g.all(),
    };
    assert!(!s.accept_permutation(&g, &[0, 0, 0, 3, 3, 3], false));
    assert!(!s.accept_permutation(&g, &[1, 2, 0, 3, 4, 5], false));
    assert!(!s.accept_permutation(&g, &[3, 4, 5, 0, 1, 2], false));
    assert!(!s.accept_permutation(&g, &[3, 4, 5, 0, 1, 2], true));
    assert_eq!(s.parent, g.all());
    assert!(s.accept_permutation(&g, &[1, 2, 0, 4, 5, 3], false));
    assert_eq!(s.root(0), s.root(2));
    assert_eq!(s.root(3), s.root(5));
    assert_ne!(s.root(0), s.root(3));
    assert!(s.accept_permutation(&g, &[5, 4, 3, 2, 1, 0], true));
    assert_eq!(s.root(0), s.root(3));
}

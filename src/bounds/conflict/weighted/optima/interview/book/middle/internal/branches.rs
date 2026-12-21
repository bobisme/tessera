//! Propose swaps of pendant trees, then check them on the actual graph.
use super::Graph;
use std::collections::{BTreeMap, VecDeque};
mod cyclic;
mod dual;

#[test]
fn require_a_full_directed_swap() {
    let mut g = Graph {
        outputs: (0..8).map(|i| (i, 0)).collect(),
        before: vec![vec![]; 8],
        after: vec![vec![]; 8],
    };
    for (a, b) in [(0, 2), (1, 3), (2, 4), (3, 5), (4, 6), (5, 6), (6, 7)] {
        g.before[b].push(a);
        g.after[a].push(b);
    }
    let mut swaps = Swaps {
        parent: g.all(),
        image: g.all(),
    };
    assert!(!swaps.accept(&g, &[(4, 5), (2, 3)]));
    assert!(!swaps.accept(&g, &[(4, 5), (2, 3), (0, 1), (1, 2)]));
    assert!(!swaps.accept(&g, &[(0, 4), (1, 5)]));
    assert_eq!(swaps.image, g.all());
    assert_eq!(swaps.parent, g.all());
    assert!(swaps.accept(&g, &[(4, 5), (2, 3), (0, 1)]));
    let classes = g.branch_classes();
    assert_eq!(classes[2], classes[3]);
    assert_eq!(classes[4], classes[5]);
    assert_ne!(classes[2], classes[5]);
    // Reverse one edge: the undirected trees still match.
    g.after[0].clear();
    g.before[2].clear();
    g.after[2].insert(0, 0);
    g.before[0].push(2);
    assert!(!swaps.accept(&g, &[(4, 5), (2, 3), (0, 1)]));
    let classes = g.branch_classes();
    assert_ne!(classes[4], classes[5]);
}

struct Swaps {
    parent: Vec<usize>,
    image: Vec<usize>,
}

impl Swaps {
    fn root(&mut self, mut i: usize) -> usize {
        while self.parent[i] != i {
            self.parent[i] = self.parent[self.parent[i]];
            i = self.parent[i];
        }
        i
    }

    // Explicit disjoint transpositions define an involution. Only edges
    // touching the support can change; check both directions at each end.
    fn accept(&mut self, g: &Graph, pairs: &[(usize, usize)]) -> bool {
        let mut valid = true;
        for &(a, b) in pairs {
            if a == b || self.image[a] != a || self.image[b] != b {
                valid = false;
                break;
            }
            self.image[a] = b;
            self.image[b] = a;
        }
        valid &= pairs.iter().all(|&(a, b)| {
            [&g.before, &g.after].iter().all(|edges| {
                edges[a].len() == edges[b].len()
                    && edges[a]
                        .iter()
                        .all(|&j| edges[b].binary_search(&self.image[j]).is_ok())
            })
        });
        for &(a, b) in pairs {
            self.image[a] = a;
            self.image[b] = b;
            if valid {
                let x = self.root(a);
                let y = self.root(b);
                self.parent[x] = y;
            }
        }
        valid
    }
}

impl Graph {
    pub(super) fn branch_classes(&self) -> Vec<usize> {
        let n = self.outputs.len();
        let mut swaps = Swaps {
            parent: self.all(),
            image: self.all(),
        };
        let mut degree: Vec<_> = (0..n)
            .map(|i| self.before[i].len() + self.after[i].len())
            .collect();
        let mut queue: VecDeque<_> = (0..n).filter(|&i| degree[i] <= 1).collect();
        let mut peeled = vec![false; n];
        // A child entry records direction, rooted shape and actual vertex.
        let mut children = vec![Vec::<(bool, usize, usize)>::new(); n];
        let mut shapes = BTreeMap::new();
        let mut first = BTreeMap::new();
        let mut pairs = Vec::new();
        // After leaf peeling, process the remaining core with all its
        // core neighbors fixed. Equal core neighborhoods include twins.
        let mut rest = 0..n;
        while let Some(i) = queue.pop_front().or_else(|| rest.find(|&i| !peeled[i])) {
            let pendant = degree[i] <= 1;
            children[i].sort_unstable();
            let shape: Vec<_> = children[i].iter().map(|&(dir, id, _)| (dir, id)).collect();
            let fresh = shapes.len();
            let id = *shapes.entry(shape).or_insert(fresh);
            let mut boundary = Vec::new();
            for (out, neighbors) in [(false, &self.before[i]), (true, &self.after[i])] {
                for &j in neighbors {
                    if peeled[j] {
                        continue;
                    }
                    boundary.push((out, j));
                    if pendant {
                        children[j].push((!out, id, i));
                        degree[j] -= 1;
                        if degree[j] == 1 {
                            queue.push_back(j);
                        }
                    }
                }
            }
            if pendant {
                peeled[i] = true;
            }
            let other = *first.entry((boundary, id)).or_insert(i);
            if other == i {
                continue;
            }
            // Pair corresponding descendants, even when their labels
            // and numeric low endpoints differ. No recursive stack.
            pairs.clear();
            pairs.push((other, i));
            let mut cursor = 0;
            while cursor < pairs.len() {
                let (a, b) = pairs[cursor];
                pairs.extend(
                    children[a]
                        .iter()
                        .zip(&children[b])
                        .map(|(l, r)| (l.2, r.2)),
                );
                cursor += 1;
            }
            swaps.accept(self, &pairs);
        }
        if peeled.contains(&false) {
            swaps.cyclic(self, &peeled);
        }
        swaps.dual(self);
        (0..n).map(|i| swaps.root(i)).collect()
    }
}

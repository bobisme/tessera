//! Index solved orders by their full directed adjacency after relabeling.
//! Local ranks only suggest an ordering. The checker needs no rank algorithm.
use super::{Graph, Remaining, State};
use std::collections::{BTreeMap, VecDeque};

#[derive(Debug, Clone)]
pub(super) struct Transport {
    pub source: Remaining,
    // Source-local vertex to current-local vertex.
    pub image: Vec<usize>,
    pub reversed: bool,
    pub depth: usize,
}

impl Transport {
    pub(super) fn check(
        &self,
        root: &Graph,
        current: &Graph,
        states: &BTreeMap<Remaining, State>,
    ) -> Result<(), String> {
        let Some(state) = states.get(&self.source) else {
            return Err("missing reuse source".into());
        };
        let n = current.outputs.len();
        if matches!(state, State::Reuse(_))
            || state.depth() != self.depth
            || self.source.len() != n
            || self.image.len() != n
            || self.source.iter().any(|&i| i >= root.outputs.len())
        {
            return Err("invalid reuse source".into());
        }
        let mut seen = vec![false; n];
        for &j in &self.image {
            if j >= n || std::mem::replace(&mut seen[j], true) {
                return Err("invalid reuse permutation".into());
            }
        }
        let original = root.restrict(&self.source);
        let target = if self.reversed {
            &current.before
        } else {
            &current.after
        };
        for (i, edges) in original.after.iter().enumerate() {
            let row = &target[self.image[i]];
            if row.len() != edges.len()
                || edges
                    .iter()
                    .any(|&j| row.binary_search(&self.image[j]).is_err())
            {
                return Err("different residual comparisons".into());
            }
        }
        Ok(())
    }
}

// Longest distance from a source (or to a sink on the transpose).
fn levels(before: &[Vec<usize>], after: &[Vec<usize>]) -> Vec<usize> {
    let mut pending: Vec<_> = before.iter().map(Vec::len).collect();
    let mut ready: VecDeque<_> = (0..pending.len()).filter(|&i| pending[i] == 0).collect();
    let mut level = vec![0; pending.len()];
    while let Some(i) = ready.pop_front() {
        for &j in &after[i] {
            level[j] = level[j].max(level[i] + 1);
            pending[j] -= 1;
            if pending[j] == 0 {
                ready.push_back(j);
            }
        }
    }
    level
}

struct Layout {
    order: Vec<usize>,
    reversed: bool,
}

fn layout(g: &Graph) -> (Vec<usize>, Layout) {
    let up = levels(&g.before, &g.after);
    let down = levels(&g.after, &g.before);
    let encode = |reversed: bool| {
        let (a, b, incoming, outgoing) = if reversed {
            (&down, &up, &g.after, &g.before)
        } else {
            (&up, &down, &g.before, &g.after)
        };
        let mut order = g.all();
        order.sort_by_key(|&i| (a[i], b[i], incoming[i].len(), outgoing[i].len()));
        let mut pos = vec![0; order.len()];
        for (i, &v) in order.iter().enumerate() {
            pos[v] = i;
        }
        let mut code = vec![order.len()];
        for &v in &order {
            code.push(outgoing[v].len());
            let start = code.len();
            code.extend(outgoing[v].iter().map(|&j| pos[j]));
            code[start..].sort_unstable();
        }
        (code, Layout { order, reversed })
    };
    let direct = encode(false);
    let reverse = encode(true);
    if reverse.0 < direct.0 {
        reverse
    } else {
        direct
    }
}

#[derive(Default)]
pub(super) struct Index(BTreeMap<Vec<usize>, (Remaining, Layout)>);

impl Index {
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    pub(super) fn lookup(
        &mut self,
        root: &Graph,
        g: &Graph,
        key: &Remaining,
        states: &BTreeMap<Remaining, State>,
    ) -> Result<Option<Transport>, String> {
        let (code, here) = layout(g);
        // All pending ancestors are strictly larger, so an equal layout
        // belongs to a finished state. Never redirect to another alias.
        let Some((source, old)) = self.0.get(&code) else {
            self.0.insert(code, (key.clone(), here));
            return Ok(None);
        };
        let mut image = vec![0; key.len()];
        for (&i, j) in old.order.iter().zip(here.order) {
            image[i] = j;
        }
        let t = Transport {
            source: source.clone(),
            image,
            reversed: old.reversed != here.reversed,
            depth: states.get(source).ok_or("unfinished reuse source")?.depth(),
        };
        t.check(root, g, states)?;
        Ok(Some(t))
    }
}

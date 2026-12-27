use super::stages::Feature;
use super::*;
use std::{collections::BTreeMap, ops::Range};

/// Hints affect only the physical plan. Bytes is an estimated workspace budget.
#[derive(Clone, Copy)]
pub struct Workload {
    pub reads: usize,
    pub edits: usize,
    pub bytes: usize,
}

#[derive(Default)]
pub(super) struct Cache {
    steps: HashMap<usize, Vec<Feature>>,
    minima: usize,
    pub stats: HashMap<usize, Moments>,
    ranks: HashMap<usize, BTreeMap<i64, usize>>,
}

impl Cache {
    /// The projections of `update` drop an item whose absolute value needs more
    /// than 64 bits, as `positive` drops one, so their totals lack it.
    pub fn complete(&self, p: &Program) -> bool {
        self.minima == 0 || p.graph.nodes.iter().all(|n| n.op != Op::Abs)
    }
    pub fn top(&self, src: usize, k: usize, desc: bool) -> Option<Vec<i64>> {
        let map = self.ranks.get(&src)?;
        let mut out = Vec::new();
        let mut it = map.iter();
        while out.len() < k {
            let (&v, &count) = if desc { it.next_back() } else { it.next() }?;
            out.extend(std::iter::repeat_n(v, count.min(k - out.len())));
        }
        Some(out)
    }
    // Avoid even copying the input if every observable operation is covered.
    // On a missing index, failed guard or short take, replay the normal graph.
    pub fn only(&self, p: &Program) -> Option<String> {
        let mut slots = vec![Value::Vector(vec![])];
        for (node, route) in p.graph.nodes.iter().zip(&p.schedule.routes) {
            slots.push(match route {
                Route::Summary => Value::Int(self.stats.get(&node.source)?.read(&node.op)?),
                Route::Rank { input, k, desc } => Value::Vector(self.top(*input, *k, *desc)?),
                Route::Skip => Value::Vector(vec![]),
                Route::Plain if Feature::of(&node.op).is_some() => Value::Vector(vec![]),
                _ => return None,
            });
        }
        if p.graph.outputs.iter().any(|(_, id)| {
            *id == 0 || matches!(p.schedule.routes[*id - 1], Route::Plain | Route::Skip)
        }) {
            return None;
        }
        Some(p.render(&slots))
    }
    fn update(&mut self, x: i64, delta: i128) {
        if x == i64::MIN {
            self.minima = self.minima.checked_add_signed(delta as isize).unwrap();
        }
        let project = |src: &usize| self.steps[src].iter().try_fold(x, |v, f| f.apply(v));
        for (&src, s) in &mut self.stats {
            if let Some(x) = project(&src) {
                s.add(x, delta);
            }
        }
        for (&src, map) in &mut self.ranks {
            let Some(x) = project(&src) else { continue };
            if delta == 1 {
                *map.entry(x).or_default() += 1
            } else {
                let c = map.get_mut(&x).unwrap();
                *c -= 1;
                if *c == 0 {
                    map.remove(&x);
                }
            }
        }
    }
}

pub struct Live<'a> {
    linear: Option<recurrence::Index<'a>>,
    program: &'a Program,
    xs: Vec<i64>,
    hints: Workload,
    cache: Cache,
}

impl Program {
    pub fn live(&self, xs: Vec<i64>, hints: Workload) -> Live<'_> {
        let mut cache = Cache::default();
        let mut bytes = hints.bytes;
        for (&src, group) in &self.schedule.groups {
            let size = (group.power + 1) * 16;
            if bytes >= size
                && let Some(steps) = self.features(src)
            {
                cache.steps.insert(src, steps);
                cache.stats.insert(src, Moments::new(&[], group.power));
                bytes -= size;
            }
        }
        let n = xs.len() as u128;
        let lg = xs.len().max(1).ilog2() as u128 + 1;
        for route in &self.schedule.routes {
            let Route::Rank { input, k, .. } = *route else {
                continue;
            };
            let size = xs.len().saturating_mul(64);
            let rebuild = n * hints.reads as u128;
            let indexed = (n + 2 * hints.edits as u128) * lg
                + (k.min(xs.len()) as u128) * hints.reads as u128;
            if k > 0
                && let Some(steps) = self.features(input)
                && rebuild > indexed
                && size <= bytes
                && !cache.ranks.contains_key(&input)
            {
                cache.steps.insert(input, steps);
                cache.ranks.insert(input, BTreeMap::new());
                bytes -= size;
            }
        }
        for &x in &xs {
            cache.update(x, 1);
        }
        Live {
            linear: self.recurrences.as_ref().and_then(|p| {
                self.input.check(&xs).ok()?;
                p.index(&xs, Workload { bytes, ..hints })
            }),
            program: self,
            xs,
            hints,
            cache,
        }
    }

    /// Half-open input ranges. Build prefix tables only when their setup
    /// beats repeated scans and the table fits the caller's workspace.
    pub fn ranges(
        &self,
        xs: &[i64],
        ranges: &[Range<usize>],
        mut bytes: usize,
    ) -> Result<Vec<String>, String> {
        let mut visits = 0usize;
        for r in ranges {
            if xs.get(r.clone()).is_none() {
                return Err(format!("invalid range {r:?}"));
            }
            visits = visits.saturating_add(r.len());
        }
        let mut tables = vec![];
        // A single minimum anywhere can make abs partial. Decline the
        // cache-only path in that case, retaining source-ordered replay.
        let has_min = self.graph.nodes.iter().any(|n| n.op == Op::Abs) && xs.contains(&i64::MIN);
        for (&src, g) in &self.schedule.groups {
            let width = g.power + 1;
            let size = (xs.len() + 1).saturating_mul(width * 16);
            let Some(steps) = self.features(src) else {
                continue;
            };
            if size > bytes || visits <= xs.len().saturating_mul(2) {
                continue;
            }
            let mut prefix = Vec::with_capacity(size / 16);
            let mut acc = Moments::new(&[], g.power);
            prefix.extend_from_slice(&acc.sums);
            for &x in xs {
                if let Some(x) = steps.iter().try_fold(x, |v, f| f.apply(v)) {
                    acc.add(x, 1);
                }
                if !acc.valid {
                    break;
                }
                prefix.extend_from_slice(&acc.sums);
            }
            if acc.valid {
                bytes -= size;
                tables.push((src, width, acc.bound, prefix));
            }
        }
        ranges
            .iter()
            .map(|r| {
                let mut cache = Cache {
                    minima: usize::from(has_min),
                    ..Default::default()
                };
                for &(src, width, bound, ref table) in &tables {
                    let sums: Option<Vec<_>> = (0..width)
                        .map(|i| table[r.end * width + i].checked_sub(table[r.start * width + i]))
                        .collect();
                    if let Some(sums) = sums {
                        cache.stats.insert(
                            src,
                            Moments {
                                sums,
                                bound,
                                valid: true,
                            },
                        );
                    }
                }
                self.evaluate(&xs[r.clone()], Some(&cache))
            })
            .collect()
    }
}

impl Live<'_> {
    pub fn indexes(&self) -> usize {
        self.cache.ranks.len()
    }
    pub fn values(&self) -> Result<String, String> {
        if let Some(index) = &self.linear {
            return Ok(self.program.render_linear(index.values()));
        }
        self.program.evaluate(&self.xs, Some(&self.cache))
    }
    /// Difference order and maximum rows touched per point edit, when indexed.
    pub fn recurrence(&self) -> Option<(usize, usize)> {
        self.linear.as_ref().map(|index| index.shape())
    }
    /// Commit one checked edit without requesting the entire output vector.
    pub fn edit(&mut self, i: usize, x: i64) -> Result<(), String> {
        if let Some(index) = &mut self.linear
            && self.program.recurrences.as_ref().unwrap().admits(x)
            && self
                .program
                .input
                .range
                .is_none_or(|(lo, hi)| (lo..=hi).contains(&x))
        {
            let old = self.xs.get_mut(i).ok_or("edit index out of bounds")?;
            index.change(i, *old, x);
            *old = x;
            return Ok(());
        }
        self.replay_edit(i, x).map(drop)
    }
    pub fn replace(&mut self, i: usize, x: i64) -> Result<String, String> {
        if self.linear.is_some() {
            self.edit(i, x)?;
            return self.values();
        }
        self.replay_edit(i, x)
    }
    fn replay_edit(&mut self, i: usize, x: i64) -> Result<String, String> {
        let old = *self.xs.get(i).ok_or("edit index out of bounds")?;
        self.linear = None;
        self.xs[i] = x;
        self.cache.update(old, -1);
        self.cache.update(x, 1);
        let result = self.values();
        if result.is_err() || self.program.recurrences.is_some() {
            if result.is_err() {
                self.xs[i] = old;
            }
            *self = self.program.live(std::mem::take(&mut self.xs), self.hints);
        }
        result
    }
}

//! Binary search on a representative chain. Only the two layers next
//! to its cut can have unknown readings once the cut is located.
use super::{Choice, Optima, Orders, QuestionBook};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlternatingInterview {
    // (output index, actual low endpoint) for each movable component.
    layers: Layers,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Layers(pub(super) Vec<Vec<(usize, i64)>>);

impl QuestionBook {
    /// Complete layers with constant adjacent width sums, including chains.
    /// No bit-mask limit or minimax budget. Unsupported blocks return None.
    pub fn alternating(
        &self,
        set: &Optima<'_>,
        block: usize,
    ) -> Result<Option<AlternatingInterview>, String> {
        Ok(Layers::extract(set, block)?
            .filter(|l| l.0.windows(3).all(|w| w[0].len() == w[2].len()))
            .map(|layers| AlternatingInterview { layers }))
    }
}

impl Layers {
    pub(super) fn extract(set: &Optima<'_>, block: usize) -> Result<Option<Self>, String> {
        let blocks = set.blocks();
        let info = &blocks.get(block).ok_or("unknown decision block")?.info;
        let mut o = Orders::new(set);
        let mut vertices = BTreeSet::new();
        for &c in &info.choices {
            let Choice::Output(i) = c else {
                return Ok(None);
            };
            if !o.binary[i + 1] {
                return Ok(None);
            }
            vertices.insert(o.component[i + 1]);
        }
        if vertices.len() != info.spanning.len() {
            return Ok(None);
        }
        let mut ready: Vec<_> = vertices
            .iter()
            .copied()
            .filter(|&i| o.incoming[i] == 0)
            .collect();
        let mut layers: Vec<Vec<(usize, i64)>> = vec![];
        let mut seen = 0;
        // Count distinct immediate-layer parents. Parallel edges and
        // transitive links cannot compensate for a missing comparison.
        let mut last = vec![None; o.incoming.len()];
        let mut parents = vec![0; o.incoming.len()];
        while !ready.is_empty() {
            ready.sort_unstable();
            let current = std::mem::take(&mut ready);
            let k = layers.len();
            let mut layer = Vec::with_capacity(current.len());
            for &v in &current {
                layer.push((
                    v - 1,
                    i64::try_from(o.minimum[v]).map_err(|_| "invalid endpoint")?,
                ));
                for &j in &o.successors[v] {
                    if !vertices.contains(&j) {
                        return Ok(None);
                    }
                    if last[j].is_none_or(|(level, _)| level != k) {
                        parents[j] = 0;
                    }
                    if last[j] != Some((k, v)) {
                        parents[j] += 1;
                    }
                    last[j] = Some((k, v));
                    o.incoming[j] -= 1;
                    if o.incoming[j] == 0 {
                        if parents[j] != current.len() {
                            return Ok(None);
                        }
                        ready.push(j);
                    }
                }
            }
            seen += current.len();
            layers.push(layer);
        }
        Ok((seen == vertices.len() && layers.len() >= 2).then_some(Self(layers)))
    }
}

impl AlternatingInterview {
    pub fn layer_count(&self) -> usize {
        self.layers.0.len()
    }
    /// Minimum adaptive answers before committing to a single-flip witness.
    pub fn rounds(&self) -> usize {
        self.layer_count().ilog2() as usize - 1
    }
    pub fn depth(&self) -> usize {
        self.layers.0[0].len() + self.layers.0[1].len() + self.rounds()
    }

    pub fn verify(&self, set: &Optima<'_>, block: usize) -> Result<(), String> {
        if QuestionBook::default().alternating(set, block)?.as_ref() != Some(self) {
            return Err("different alternating block".into());
        }
        Ok(())
    }

    /// Replay actual answers. Representatives are monotone after each
    /// reading is normalized relative to its own low endpoint.
    pub fn next(&self, answers: &[i64]) -> Result<Option<(usize, [i64; 2])>, String> {
        self.layers.replay(answers, |l, r| l + (r - l) / 2)
    }
}

impl Layers {
    pub(super) fn replay(
        &self,
        answers: &[i64],
        mut pivot: impl FnMut(usize, usize) -> usize,
    ) -> Result<Option<(usize, [i64; 2])>, String> {
        let mut given = answers.iter();
        let mut ask = |low: i64| -> Result<Option<bool>, String> {
            match given.next() {
                None => Ok(None),
                Some(&x) if x == low || x == low + 1 => Ok(Some(x != low)),
                _ => Err("answer outside binary window".into()),
            }
        };
        let (mut l, mut r) = (0, self.0.len());
        while l < r {
            let mid = pivot(l, r);
            let (i, low) = self.0[mid][0];
            match ask(low)? {
                None => return Ok(Some((i, [low, low + 1]))),
                Some(true) => r = mid,
                Some(false) => l = mid + 1,
            }
        }
        // If any member of the last low-representative layer is high,
        // every member of the next layer is already fixed high.
        let mut forced = false;
        for layer in &self.0[l.saturating_sub(1)..(l + 1).min(self.0.len())] {
            if forced {
                break;
            }
            for &(i, low) in &layer[1..] {
                let Some(high) = ask(low)? else {
                    return Ok(Some((i, [low, low + 1])));
                };
                forced |= high;
            }
        }
        if given.next().is_some() {
            return Err("extra answer".into());
        }
        Ok(None)
    }
}

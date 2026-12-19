use super::*;
mod active;
mod projection;
pub use active::{Experiment, ExperimentResult, Probe};

type Signature = [i128; PROBES.len()];
type Parts = [(i64, usize); 2];

/// Build once per book. Index entries contain predictions, never proofs.
pub struct LawPairs<'a> {
    book: &'a LawBook,
    entries: Vec<(Conjecture, Signature)>,
    residues: Vec<projection::Row>,
}

impl LawBook {
    pub fn pairs(&self) -> LawPairs<'_> {
        let mut entries = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for shape in &self.0 {
            let degree = shape.iter().map(|(i, j, _)| i + j).max().unwrap();
            for step in 1..=DEGREE / degree.max(1) {
                for offset in 0..=(DEGREE - degree * step) / 2 {
                    let terms: Terms = shape
                        .iter()
                        .map(|&(i, j, c)| ((offset + step * i, offset + step * j), c))
                        .collect();
                    if !seen.insert(terms.clone()) {
                        continue;
                    }
                    let law = Conjecture { terms };
                    // Probe magnitudes ≤3, lengths ≤4 and degree ≤10.
                    let values = std::array::from_fn(|k| law.predict(PROBES[k]).unwrap());
                    entries.push((law, values));
                }
            }
        }
        let residues = entries.iter().map(|(_, s)| projection::reduce(s)).collect();
        LawPairs {
            book: self,
            entries,
            residues,
        }
    }
}

// Solve two independent equations. Refuse nonintegral, degenerate or
// oversized multipliers. The other probes can still refute this fit.
fn solve(a: &Signature, b: &Signature, y: &Signature) -> Option<(i64, i64)> {
    let det = |p: &Signature, q: &Signature, i: usize, j: usize| {
        p[i].checked_mul(q[j])?.checked_sub(p[j].checked_mul(q[i])?)
    };
    let i = a.iter().position(|&v| v != 0)?;
    for j in 0..a.len() {
        let d = det(a, b, i, j)?;
        if d == 0 {
            continue;
        }
        let u = det(y, b, i, j)?;
        let v = det(a, y, i, j)?;
        if u == 0 || v == 0 || u.checked_rem(d)? != 0 || v.checked_rem(d)? != 0 {
            return None;
        }
        let u = i64::try_from(u.checked_div(d)?).ok()?;
        let v = i64::try_from(v.checked_div(d)?).ok()?;
        for k in 0..a.len() {
            if a[k]
                .checked_mul(u.into())?
                .checked_add(b[k].checked_mul(v.into())?)?
                != y[k]
            {
                return None;
            }
        }
        return Some((u, v));
    }
    None
}

impl LawPairs<'_> {
    pub fn patterns(&self) -> usize {
        self.entries.len()
    }
    pub fn pattern(&self, i: usize) -> Option<&Conjecture> {
        self.entries.get(i).map(|x| &x.0)
    }
    pub fn discover(
        &self,
        budget: usize,
        read: impl FnMut(&[i64]) -> Result<i64, String>,
    ) -> Result<LawSearch, String> {
        self.book.search(
            budget,
            read,
            self.book.prefers_homogeneous(),
            Some((self, true)),
        )
    }
    /// Reference traversal for differential checks and timing comparisons.
    pub fn discover_exhaustive(
        &self,
        budget: usize,
        read: impl FnMut(&[i64]) -> Result<i64, String>,
    ) -> Result<LawSearch, String> {
        self.book.search(
            budget,
            read,
            self.book.prefers_homogeneous(),
            Some((self, false)),
        )
    }
    fn exhaustive(&self, y: &Signature) -> Option<Parts> {
        for (j, (_, b)) in self.entries.iter().enumerate() {
            for (i, (_, a)) in self.entries[..j].iter().enumerate() {
                if let Some((u, v)) = solve(a, b, y) {
                    return Some([(u, i), (v, j)]);
                }
            }
        }
        None
    }
    pub(super) fn combine(
        &self,
        cache: &BTreeMap<Vec<i64>, i64>,
        indexed: bool,
    ) -> Option<(Conjecture, Parts)> {
        let y = std::array::from_fn(|k| i128::from(cache[PROBES[k]]));
        let parts = if indexed {
            self.projected(&y)
        } else {
            self.exhaustive(&y)
        }?;
        let mut terms = Terms::new();
        for (scale, id) in parts {
            for (&k, &c) in &self.entries[id].0.terms {
                let entry = terms.entry(k).or_default();
                *entry = entry.checked_add(c.checked_mul(scale)?)?;
            }
        }
        terms.retain(|_, c| *c != 0);
        Some((Conjecture { terms }, parts))
    }
}

use super::{GapLaw, Samples};
use std::collections::{BTreeMap, BTreeSet};

/// Curvature of the candidate on nonnegative distances, independent of
/// whether the initial rate is positive or negative.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum GapShape {
    Linear,
    Convex,
    Concave,
    Mixed,
}

#[derive(Debug)]
pub struct GapRefinement {
    pub observations: usize,
    /// Challenges returned by the external checker, including a final
    /// challenge if the budget ran out before it could be sampled.
    pub challenges: Vec<i64>,
    pub conjecture: Option<GapLaw>,
    /// An observed violation of the zero or pair-sum checks.
    pub witness: Option<Vec<i64>>,
}

impl GapLaw {
    pub fn shape(&self) -> GapShape {
        let changes = self.hinges.iter().filter(|(t, _)| *t > 0);
        match (
            changes.clone().any(|(_, w)| *w > 0),
            changes.clone().any(|(_, w)| *w < 0),
        ) {
            (false, false) => GapShape::Linear,
            (true, false) => GapShape::Convex,
            (false, true) => GapShape::Concave,
            (true, true) => GapShape::Mixed,
        }
    }

    /// Ask a separate checker for a distance where the current guess fails.
    /// Only the distance crosses this boundary; `read` supplies its cost.
    /// `None` from the checker stops search but never certifies the answer.
    pub fn refine(
        budget: usize,
        read: impl FnMut(&[i64]) -> Result<i64, String>,
        mut challenge: impl FnMut(&GapLaw) -> Result<Option<i64>, String>,
    ) -> Result<GapRefinement, String> {
        let mut samples = Samples {
            read,
            budget,
            cache: BTreeMap::new(),
            witness: None,
        };
        let mut challenges = vec![];
        let conjecture = samples.refine(&mut challenges, &mut challenge)?;
        Ok(GapRefinement {
            observations: samples.cache.len(),
            challenges,
            conjecture,
            witness: samples.witness,
        })
    }

    /// Reference checker for absolute-rate bands. Both functions are affine
    /// between consecutive knots. Check the far end first to avoid handing
    /// the learner the first change point directly.
    pub fn challenge_bands(&self, bands: &[(i64, i64)]) -> Result<Option<i64>, String> {
        Self::validate_bands(bands)?;
        let mut knots: BTreeSet<_> = bands
            .iter()
            .map(|b| b.0)
            .chain(self.hinges.iter().map(|h| h.0))
            .collect();
        let last = knots.last().copied().unwrap_or(0);
        let tail = last.checked_add(1).ok_or("tail exceeds query range")?;
        knots.insert(i64::try_from((tail as u64).next_power_of_two()).unwrap_or(i64::MAX));
        for d in knots.into_iter().rev() {
            let mut cost = 0i128;
            for (i, &(start, rate)) in bands.iter().enumerate() {
                let end = bands.get(i + 1).map_or(d, |b| b.0.min(d));
                cost += i128::from((end - start).max(0)) * i128::from(rate);
            }
            if self.predict(&[0, d]).ok_or("gap prediction overflow")? != cost {
                return Ok(Some(d));
            }
        }
        Ok(None)
    }
}

impl<F: FnMut(&[i64]) -> Result<i64, String>> Samples<F> {
    // Fit over [lo, hi]. Equal endpoint slopes alone can hide a bump.
    // Require agreement with the chord as well. Cancelling changes may
    // still escape; the checker can force an interior split next round.
    fn segment(
        &mut self,
        lo: i64,
        hi: i64,
        rate: &mut i128,
        law: &mut GapLaw,
    ) -> Result<bool, String> {
        let Some(left) = self.slope(lo)? else {
            return Ok(false);
        };
        let Some(right) = self.slope(hi - 1)? else {
            return Ok(false);
        };
        let rise = i128::from(self.cache[&[0, hi][..]]) - i128::from(self.cache[&[0, lo][..]]);
        if left == right && left.checked_mul(i128::from(hi - lo)) == Some(rise) {
            if *rate != left {
                law.hinges.push((lo, left - *rate));
            }
            *rate = left;
            return Ok(true);
        }
        let mid = lo + (hi - lo) / 2;
        Ok(self.segment(lo, mid, rate, law)? && self.segment(mid, hi, rate, law)?)
    }

    fn refine(
        &mut self,
        challenges: &mut Vec<i64>,
        challenge: &mut impl FnMut(&GapLaw) -> Result<Option<i64>, String>,
    ) -> Result<Option<GapLaw>, String> {
        // Include all pair distances in the validation arrays. A mismatch
        // there cannot be repaired by adding a threshold elsewhere.
        for xs in [&[][..], &[-2], &[3, -2], &[-2, 0, 3, 3]] {
            if self.get(xs)?.is_none() {
                return Ok(None);
            }
        }
        let mut anchors = BTreeSet::from([0, 1, 2, 3, 5]);
        loop {
            let mut law = GapLaw { hinges: vec![] };
            let mut rate = 0;
            for (&lo, &hi) in anchors.iter().zip(anchors.iter().skip(1)) {
                if !self.segment(lo, hi, &mut rate, &mut law)? {
                    return Ok(None);
                }
            }
            // Preserve earlier interior observations even when adding a
            // challenge changes the bisection tree.
            let mut retry = false;
            for (xs, &v) in &self.cache {
                if law.predict(xs) != Some(v.into()) {
                    if let [0, d] = xs.as_slice()
                        && anchors.insert(*d)
                    {
                        retry = true;
                    } else {
                        self.witness = Some(xs.clone());
                        return Ok(None);
                    }
                }
            }
            if retry {
                continue;
            }
            let Some(d) = challenge(&law)? else {
                return Ok(Some(law));
            };
            if d < 0 || !anchors.insert(d) {
                return Err("invalid or repeated gap challenge".into());
            }
            challenges.push(d);
            let Some(v) = self.get(&[0, d])? else {
                return Ok(None);
            };
            if law.predict(&[0, d]) == Some(v) {
                return Err("gap challenge agrees with conjecture".into());
            }
        }
    }
}

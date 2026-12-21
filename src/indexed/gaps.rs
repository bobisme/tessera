//! Discovery of costs on unordered integer gaps.
//! Independent of the indexed polynomial parser and its checked execution.
use std::collections::BTreeMap;
mod interactions;
pub use interactions::{InteractionLaw, InteractionPlan};
mod properties;
mod refine;
pub use properties::{GapProperties, GapSolutions, GapViolation};
pub use refine::{GapRefinement, GapShape};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GapLaw {
    // (threshold, signed change in discrete slope)
    hinges: Vec<(i64, i128)>,
}

#[derive(Debug)]
pub struct GapSearch {
    pub observations: usize,
    pub conjecture: Option<GapLaw>,
    pub witness: Option<Vec<i64>>,
}

struct Samples<F> {
    read: F,
    budget: usize,
    cache: BTreeMap<Vec<i64>, i64>,
    witness: Option<Vec<i64>>,
}

impl<F: FnMut(&[i64]) -> Result<i64, String>> Samples<F> {
    fn get(&mut self, xs: &[i64]) -> Result<Option<i128>, String> {
        if let Some(&y) = self.cache.get(xs) {
            return Ok(Some(y.into()));
        }
        if self.cache.len() == self.budget {
            return Ok(None);
        }
        let y = (self.read)(xs)?;
        self.cache.insert(xs.to_vec(), y);
        Ok(Some(y.into()))
    }

    fn slope(&mut self, k: i64) -> Result<Option<i128>, String> {
        let Some(a) = self.get(&[0, k])? else {
            return Ok(None);
        };
        Ok(self.get(&[0, k + 1])?.map(|b| b - a))
    }

    // Nondecreasing slopes imply that equal endpoints certify an entire
    // interval *conditional on convexity*. Record only changes in slope.
    fn split(
        &mut self,
        lo: i64,
        hi: i64,
        left: i128,
        right: i128,
        law: &mut GapLaw,
    ) -> Result<bool, String> {
        if left > right {
            self.witness = Some(vec![0, hi]);
            return Ok(false);
        }
        if left == right {
            return Ok(true);
        }
        if hi - lo == 1 {
            law.hinges.push((hi, right - left));
            return Ok(true);
        }
        let mid = lo + (hi - lo) / 2;
        let Some(s) = self.slope(mid)? else {
            return Ok(false);
        };
        Ok(self.split(lo, mid, left, s, law)? && self.split(mid, hi, s, right, law)?)
    }

    fn infer(&mut self, horizon: i64) -> Result<Option<GapLaw>, String> {
        let mut law = GapLaw { hinges: vec![] };
        let Some(first) = self.slope(0)? else {
            return Ok(None);
        };
        if first < 0 {
            self.witness = Some(vec![0, 1]);
            return Ok(None);
        }
        if first > 0 {
            law.hinges.push((0, first));
        }
        let Some(last) = self.slope(horizon)? else {
            return Ok(None);
        };
        if !self.split(0, horizon, first, last, &mut law)? {
            return Ok(None);
        }
        let far = horizon.saturating_mul(2).saturating_add(1);
        for xs in [&[][..], &[-2], &[3, -2], &[-2, 0, 3, 3], &[0, far]] {
            if self.get(xs)?.is_none() {
                return Ok(None);
            }
        }
        for (xs, &answer) in &self.cache {
            if law.predict(xs) != Some(answer.into()) {
                self.witness = Some(xs.clone());
                return Ok(None);
            }
        }
        Ok(Some(law))
    }
}

impl GapLaw {
    /// Assume an unordered pair sum, zero cost at zero, nonnegative
    /// nondecreasing integer slopes, and no slope changes after `horizon`.
    /// A fit is a conjecture. Samples alone cannot establish these assumptions.
    pub fn discover(
        horizon: i64,
        budget: usize,
        read: impl FnMut(&[i64]) -> Result<i64, String>,
    ) -> Result<GapSearch, String> {
        if !(1..i64::MAX).contains(&horizon) {
            return Err("expected 1 <= horizon < i64::MAX".into());
        }
        let mut samples = Samples {
            read,
            budget,
            cache: BTreeMap::new(),
            witness: None,
        };
        let conjecture = samples.infer(horizon)?;
        Ok(GapSearch {
            observations: samples.cache.len(),
            witness: samples.witness,
            conjecture,
        })
    }

    pub fn hinges(&self) -> &[(i64, i128)] {
        &self.hinges
    }

    fn validate_bands(bands: &[(i64, i64)]) -> Result<(), String> {
        if bands.iter().any(|&(t, _)| t < 0) || bands.windows(2).any(|w| w[0].0 >= w[1].0) {
            return Err("expected strictly increasing nonnegative starts".into());
        }
        Ok(())
    }

    /// Export a standalone Lean obligation against an independent tariff:
    /// each (start, rate) sets the absolute rate until the next start.
    /// A failed proof rejects the fit. No sampled answers enter the proof.
    pub fn lean_bands(&self, bands: &[(i64, i64)]) -> Result<String, String> {
        Self::validate_bands(bands)?;
        let sum = |parts: Vec<String>| {
            if parts.is_empty() {
                "0".into()
            } else {
                parts.join(" + ")
            }
        };
        let source = sum(bands
            .iter()
            .enumerate()
            .map(|(i, &(t, rate))| {
                let end = bands
                    .get(i + 1)
                    .map_or("d".into(), |&(u, _)| format!("(min d {u})"));
                format!("({rate}) * max ({end} - {t}) 0")
            })
            .collect());
        let parameter = if bands.is_empty() { "_" } else { "d" };
        let (target, result, arguments, proof) = self.lean_sweep();
        Ok(format!(
            "{}\nnamespace Gaps\nset_option maxHeartbeats 4000000\ndef tariff ({parameter} : Int) : Int := {source}\ntheorem discovered {arguments} :\n    score xs tariff = {result} := by\n  have h : tariff = fun d => {target} := by\n    funext d\n    unfold tariff\n    omega\n  rw [h]\n  {proof}\n#print axioms discovered\nend Gaps\n",
            include_str!("../../verification/Gaps.lean")
        ))
    }

    fn lean_sweep(&self) -> (String, String, &'static str, &'static str) {
        let sum = |parts: Vec<String>| {
            if parts.is_empty() {
                "0".into()
            } else {
                parts.join(" + ")
            }
        };
        let target = sum(self
            .hinges
            .iter()
            .map(|(t, w)| format!("({w}) * max (d - {t}) 0"))
            .collect());
        let result = sum(self
            .hinges
            .iter()
            .map(|(t, w)| format!("({w}) * sweep ys {t} (cuts.left {t})"))
            .collect());
        let (arguments, proof) = if self.hinges.is_empty() {
            ("(xs : List Int)", "exact zeroScore xs")
        } else if self.hinges.len() == 1 {
            (
                "{xs ys : List Int} (p : xs.Perm ys) (cuts : Cuts ys)",
                "rw [scoreTimes, useCut p cuts]",
            )
        } else {
            (
                "{xs ys : List Int} (p : xs.Perm ys) (cuts : Cuts ys)",
                "simp only [scorePlus, scoreTimes, useCut p cuts]",
            )
        };
        (target, result, arguments, proof)
    }

    /// Mathematical prediction only. Sort once; for each hinge maintain
    /// the count and sum of readings strictly below the moving cut.
    pub fn predict(&self, xs: &[i64]) -> Option<i128> {
        if self.hinges.is_empty() {
            return Some(0);
        }
        let mut sorted = xs.to_vec();
        sorted.sort_unstable();
        let mut score = 0i128;
        for &(threshold, weight) in &self.hinges {
            let (mut count, mut sum) = (0usize, 0i128);
            for &x in &sorted {
                let cut = i128::from(x) - i128::from(threshold);
                while count < sorted.len() && i128::from(sorted[count]) < cut {
                    sum = sum.checked_add(i128::from(sorted[count]))?;
                    count += 1;
                }
                let excess = cut.checked_mul(count as i128)?.checked_sub(sum)?;
                score = score.checked_add(weight.checked_mul(excess)?)?;
            }
        }
        Some(score)
    }
}

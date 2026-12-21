use super::GapLaw;

/// Explicit specification, never inferred from finite examples.
#[derive(Clone, Copy, Debug)]
pub enum InteractionLaw {
    Unspecified,
    /// Empty and singleton scores vanish. Inserting x and y has the
    /// same mixed difference in every background (Gaps.Stable).
    Stable,
}

#[derive(Debug)]
pub struct InteractionPlan {
    bands: Vec<(i64, i64)>,
    gap: GapLaw,
}

impl InteractionLaw {
    /// Pair cost starts at zero. Each (distance, rate) sets its absolute
    /// discrete slope from that distance onward, initially zero.
    pub fn synthesize(self, bands: &[(i64, i64)]) -> Result<Option<InteractionPlan>, String> {
        GapLaw::validate_bands(bands)?;
        if matches!(self, Self::Unspecified) {
            return Ok(None);
        }
        // A hinge contributes a unit slope to every later interval.
        // Solve the triangular system by subtracting the slope so far.
        let mut hinges = Vec::new();
        let mut slope = 0;
        for &(t, rate) in bands {
            let delta = i128::from(rate) - slope;
            if delta != 0 {
                hinges.push((t, delta));
                slope += delta;
            }
        }
        Ok(Some(InteractionPlan {
            bands: bands.to_vec(),
            gap: GapLaw { hinges },
        }))
    }
}

impl InteractionPlan {
    pub fn total(&self, xs: &[i64]) -> Option<i128> {
        self.gap.predict(xs)
    }

    /// Insertion marginal at each input value. Self-cost is zero.
    /// O(n log n + kn) time, O(n) storage for k changes of slope.
    /// None means a checked intermediate overflowed.
    pub fn contributions(&self, xs: &[i64]) -> Option<Vec<i128>> {
        let mut result = vec![0i128; xs.len()];
        let mut order: Vec<_> = (0..xs.len()).collect();
        order.sort_unstable_by_key(|&i| xs[i]);
        // Reflect the readings to reuse the left-prefix identity on the right.
        for sign in [1i128, -1] {
            let value = |i: usize| sign * i128::from(xs[i]);
            for &(t, w) in self.gap.hinges() {
                let (mut n, mut sum) = (0, 0i128);
                for &i in &order {
                    let cut = value(i) - i128::from(t);
                    while n < order.len() && value(order[n]) < cut {
                        sum = sum.checked_add(value(order[n]))?;
                        n += 1;
                    }
                    let excess = cut.checked_mul(n as i128)?.checked_sub(sum)?;
                    result[i] = result[i].checked_add(w.checked_mul(excess)?)?;
                }
            }
            order.reverse();
        }
        Some(result)
    }

    /// Standalone conditional proof for the total and both directions
    /// of every marginal. No Rust arithmetic or sorting is axiomatized.
    pub fn lean(&self) -> Result<String, String> {
        let base = self.gap.lean_bands(&self.bands)?;
        let structural = include_str!("../../../verification/Interactions.lean");
        let (target, sweep, args, _) = self.gap.lean_sweep();
        let (apply, side, proof) = if self.gap.hinges.is_empty() {
            (
                "discovered xs",
                "0".to_owned(),
                "unfold half\n  induction xs <;> simp_all".to_owned(),
            )
        } else {
            let side = self.gap.hinges.iter().map(|(t,w)| format!(
                "({w}) * ((x-{t}) * ((cuts.left {t} x).length : Int) - (cuts.left {t} x).sum)"
            )).collect::<Vec<_>>().join(" + ");
            (
                "discovered p cuts",
                side,
                if self.gap.hinges.len() == 1 {
                    "rw [halfTimes, halfCut p cuts]"
                } else {
                    "simp only [halfPlus, halfTimes, halfCut p cuts]"
                }
                .to_owned(),
            )
        };
        let combine = if self.gap.hinges.is_empty() {
            "theorem contribution {f} (h : Stable f)
    (pair : ∀ x y, f [x,y] = tariff (x-y) + tariff (y-x)) (xs : List Int) (x : Int) :
    f (x::xs) - f xs = 0 := by
  rw [sides h tariff pair, oneSide, oneSide, Int.zero_add]"
                .to_owned()
        } else {
            format!(
                r#"def prefixCost {{ys : List Int}} (cuts : Cuts ys) (x : Int) : Int := {side}

theorem contribution {{f}} (h : Stable f)
    (pair : ∀ x y, f [x,y] = tariff (x-y) + tariff (y-x))
    {{xs ys zs : List Int}} (p : xs.Perm ys) (q : (xs.map Int.neg).Perm zs)
    (left : Cuts ys) (right : Cuts zs) (x : Int) :
    f (x::xs) - f xs = prefixCost left x + prefixCost right (-x) := by
  rw [sides h tariff pair, oneSide p left, oneSide q right]
  rfl"#
            )
        };
        Ok(format!(
            r#"{base}
{structural}
namespace Gaps
theorem total {{f}} (h : Stable f)
    (pair : ∀ x y, f [x,y] = tariff (x-y) + tariff (y-x)) {args} :
    f xs = {sweep} := by
  rw [asScore h tariff (by unfold tariff; omega) pair]
  exact {apply}

theorem oneSide {args} (x : Int) :
    half xs x tariff = {side} := by
  have h : tariff = fun d => {target} := by
    funext d
    unfold tariff
    omega
  rw [h]
  {proof}
{combine}
#print axioms contribution
#print axioms decompose
#print axioms total
#print axioms sides
#print axioms oneSide
end Gaps
"#
        ))
    }
}

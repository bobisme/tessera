use super::GapLaw;
use std::collections::BTreeMap;
use std::fmt::Write;

/// Zero at zero, monotone, bounded increase per unit, and an upper bound.
/// Anchors are approved observations at nonnegative distances.
#[derive(Debug)]
pub struct GapProperties {
    step: i64,
    cap: i64,
    points: BTreeMap<i64, i64>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum GapSolutions {
    Unique(GapLaw),
    Ambiguous {
        lower: GapLaw,
        upper: GapLaw,
        distance: i64,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum GapViolation {
    Anchor {
        distance: i64,
        expected: i64,
        actual: i128,
    },
    Rate {
        start: i64,
        rate: i128,
    },
    Cap {
        distance: i128,
    },
}

// Allocate as much rise as possible at the beginning or end of a span.
// A non-divisible rise leaves one partial step. Store only rate changes.
#[derive(Default)]
struct Curve {
    rate: i128,
    hinges: Vec<(i64, i128)>,
}

impl Curve {
    fn set(&mut self, at: i64, rate: i128) {
        if rate != self.rate {
            self.hinges.push((at, rate - self.rate));
            self.rate = rate;
        }
    }

    fn span(&mut self, a: i64, b: i64, rise: i64, step: i64, early: bool) {
        if rise == 0 {
            self.set(a, 0);
            return;
        }
        let full = rise / step;
        let rem = rise % step;
        let partial = i64::from(rem != 0);
        let start = if early { a } else { b - full - partial };
        if start > a {
            self.set(a, 0);
        }
        let middle = if early { start + full } else { start };
        if !early && rem != 0 {
            self.set(middle, rem.into());
        }
        if full != 0 {
            self.set(if early { start } else { start + partial }, step.into());
        }
        if early && rem != 0 {
            self.set(middle, rem.into());
        }
        let end = start + full + partial;
        if end < b {
            self.set(end, 0);
        }
    }

    fn finish(mut self, end: i64) -> GapLaw {
        self.set(end, 0);
        GapLaw {
            hinges: self.hinges,
        }
    }
}

impl GapProperties {
    pub fn new(step: i64, cap: i64, anchors: &[(i64, i64)]) -> Result<Self, String> {
        if step < 0 || cap < 0 {
            return Err("negative rate bound or cap".into());
        }
        let mut points = BTreeMap::from([(0, 0)]);
        for &(d, v) in anchors {
            if d < 0 || !(0..=cap).contains(&v) || points.insert(d, v).is_some_and(|old| old != v) {
                return Err(format!("inconsistent anchor at {d}"));
            }
        }
        for ((&a, &x), (&b, &y)) in points.iter().zip(points.iter().skip(1)) {
            if y < x || i128::from(y - x) > i128::from(step) * i128::from(b - a) {
                return Err(format!("incompatible anchors at {a} and {b}"));
            }
        }
        Ok(Self { step, cap, points })
    }

    /// Construct pointwise extrema over all integer distances. The cap
    /// need never be reached, so the lower tail stays flat. Ask about
    /// the first distance where the allowed range is widest.
    pub fn solve(&self) -> Result<GapSolutions, String> {
        let (mut lower, mut upper) = (Curve::default(), Curve::default());
        let (mut a, mut x) = (0, 0);
        let mut witness = None;
        let mut widest = 0i128;
        let step = i128::from(self.step);
        for (&b, &y) in self.points.iter().skip(1) {
            lower.span(a, b, y - x, self.step, false);
            upper.span(a, b, y - x, self.step, true);
            // At offset k the width is min(rise, slack, k*step, (n-k)*step).
            // The middle attains its maximum, sometimes on a plateau.
            let rise = i128::from(y - x);
            let n = i128::from(b - a);
            let width = rise.min(n * step - rise).min((n / 2) * step);
            if width > widest {
                widest = width;
                witness = Some(a + ((width + step - 1) / step) as i64);
            }
            (a, x) = (b, y);
        }
        let lower = lower.finish(a);
        if self.step > 0 && x < self.cap {
            let rise = self.cap - x;
            let length = 1 + (rise - 1) / self.step;
            let end = a
                .checked_add(length)
                .ok_or("upper curve exceeds i64 threshold range")?;
            if i128::from(rise) > widest {
                witness = Some(end);
            }
            upper.span(a, end, rise, self.step, true);
            a = end;
        }
        Ok(match witness {
            Some(distance) => GapSolutions::Ambiguous {
                lower,
                upper: upper.finish(a),
                distance,
            },
            None => GapSolutions::Unique(lower),
        })
    }

    /// Check a conjecture directly against the rules, without a reference
    /// formula. A rate violation concerns the pair of gaps start, start+1.
    pub fn violation(&self, law: &GapLaw) -> Result<Option<GapViolation>, String> {
        for (&distance, &expected) in &self.points {
            let actual = law
                .predict(&[0, distance])
                .ok_or("gap prediction overflow")?;
            if actual != expected.into() {
                return Ok(Some(GapViolation::Anchor {
                    distance,
                    expected,
                    actual,
                }));
            }
        }
        let (mut value, mut rate, mut last) = (0i128, 0i128, 0i64);
        for &(start, change) in &law.hinges {
            value += rate * i128::from(start - last);
            if value > self.cap.into() {
                return Ok(Some(GapViolation::Cap {
                    distance: start.into(),
                }));
            }
            rate += change;
            if !(0..=self.step.into()).contains(&rate) {
                return Ok(Some(GapViolation::Rate { start, rate }));
            }
            last = start;
        }
        Ok((rate > 0).then(|| GapViolation::Cap {
            distance: i128::from(last) + (i128::from(self.cap) - value) / rate + 1,
        }))
    }

    /// Emit existence, uniqueness among arbitrary integer functions, and
    /// the conditional sweep identity. Never pick a side of an ambiguity.
    pub fn lean_unique(&self) -> Result<String, String> {
        let GapSolutions::Unique(law) = self.solve()? else {
            return Err("ambiguous gap properties".into());
        };
        let (target, result, args, proof) = law.lean_sweep();
        let mut fields = String::new();
        let mut bounds = String::new();
        for (&d, &v) in &self.points {
            writeln!(fields, "  at{d} : f {d} = {v}").unwrap();
            writeln!(
                bounds,
                "  have a{d} := h.at{d}\n  have l{d} := h.step {d} d\n  have u{d} := h.step d {d}"
            )
            .unwrap();
        }
        let parameter = if law.hinges.is_empty() { "_" } else { "d" };
        let cap = self.cap;
        let step = self.step;
        Ok(format!(
            r#"{base}
namespace Gaps
set_option maxHeartbeats 4000000
structure Rules (f : Int → Int) : Prop where
  zero : ∀ d, d ≤ 0 → f d = 0
  cap : ∀ d, f d ≤ {cap}
  step : ∀ x y, f x - f y ≤ {step} * max (x-y) 0
{fields}
def candidate ({parameter} : Int) : Int := {target}

theorem existsLaw : Rules candidate := by
  constructor <;> intros <;> unfold candidate <;> omega

theorem uniqueLaw (f : Int → Int) (h : Rules f) : f = candidate := by
  funext d
  have z := h.zero d
  have c := h.cap d
{bounds}  unfold candidate
  omega

theorem discovered (f : Int → Int) (h : Rules f) {args} :
    score xs f = {result} := by
  rw [uniqueLaw f h]
  unfold candidate
  {proof}
#print axioms existsLaw
#print axioms discovered
end Gaps
"#,
            base = include_str!("../../../verification/Gaps.lean")
        ))
    }
}

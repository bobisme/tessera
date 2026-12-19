//! Preserve checked source operations separately from choosing a physical
//! accumulator for the algebraically equivalent moment calculation.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accumulator {
    I32,
    I64,
    I128,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrefixRule {
    Uniform,
    Monotone,
    SignedMass { lower: i128, upper: i128 },
}
#[derive(Debug)]
pub struct Decision {
    pub accumulator: Accumulator,
    pub center: i128,
    pub values: Vec<i64>,
    pub rules: Vec<PrefixRule>,
}

impl Plan<'_> {
    pub fn safety(&self, xs: &[i64]) -> String {
        let mut text = format!("Indexed reduction · {} inputs\n", xs.len());
        match self.adaptive(xs) {
            Err(reason) => writeln!(text, "Ordered replay required: {reason}.").unwrap(),
            Ok(d) => {
                let width = match d.accumulator {
                    Accumulator::I32 => "i32",
                    Accumulator::I64 => "i64",
                    Accumulator::I128 => "i128",
                };
                writeln!(
                    text,
                    "Moments: {width}, center = {}. Source intermediates fit i64.",
                    d.center
                )
                .unwrap();
                for (((name, _), rule), v) in self.program.fields.iter().zip(d.rules).zip(d.values)
                {
                    let reason = match rule {
                        PrefixRule::Uniform => "term interval × count".into(),
                        PrefixRule::Monotone => {
                            "one sign; prefixes lie between zero and the result".into()
                        }
                        PrefixRule::SignedMass { lower, upper } => {
                            format!("signed mass bounds [{lower}, {upper}]")
                        }
                    };
                    writeln!(text, "{name} = {v} · i64 prefixes safe: {reason}.").unwrap();
                }
            }
        }
        text.trim_end().into()
    }
    // Bound powers, running sums, coefficient products and every partial
    // sum of the final polynomial. Saturation only rules out narrow paths.
    fn width(&self, n: usize, m: u128) -> Accumulator {
        let m = m.max(1);
        let n = n as u128;
        let mut bound = n.saturating_mul(m.saturating_pow(self.max_power as u32));
        for f in &self.fields {
            let count = n.saturating_pow(f.axes as u32);
            let sum = f.terms.iter().fold(0u128, |sum, (&(i, j), c)| {
                sum.saturating_add(
                    (c.unsigned_abs() as u128)
                        .saturating_mul(count)
                        .saturating_mul(m.saturating_pow((i + j) as u32)),
                )
            });
            bound = bound.max(sum);
        }
        if bound <= i32::MAX as u128 {
            Accumulator::I32
        } else if bound <= i64::MAX as u128 {
            Accumulator::I64
        } else {
            Accumulator::I128
        }
    }

    /// Err means replay the original ordered loop, never that the source failed.
    pub fn adaptive(&self, xs: &[i64]) -> Result<Decision, String> {
        let n = xs.len();
        let (lo, hi) = xs.first().map_or((0, 0), |&v| {
            xs.iter().fold((v, v), |(l, h), &x| (l.min(x), h.max(x)))
        });
        let center = if self.fields.iter().all(|f| f.centered) {
            (lo as i128 + hi as i128) / 2
        } else {
            0
        };
        let m = (lo as i128 - center)
            .unsigned_abs()
            .max((hi as i128 - center).unsigned_abs());
        let accumulator = self.width(n, m);
        let intervals = self
            .program
            .fields
            .iter()
            .map(|(name, r)| {
                r.interval(lo, hi)
                    .ok_or_else(|| format!("{name}: source intermediate may overflow i64"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        // Narrow paths have a proven envelope. Wide arithmetic is checked
        // even when the conservative bound exceeds 128 bits.
        macro_rules! calculate {
            ($ty:ty) => {{
                let mut s = vec![0 as $ty; self.max_power + 1];
                s[0] = n as $ty;
                for &x in xs {
                    let x = (x as i128 - center) as $ty;
                    let mut power = 1 as $ty;
                    for t in &mut s[1..] {
                        power = power.checked_mul(x)?;
                        *t = t.checked_add(power)?;
                    }
                }
                self.fields
                    .iter()
                    .map(|f| {
                        let result = f.terms.iter().try_fold(0 as $ty, |sum, (&(i, j), &c)| {
                            let v = (c as $ty).checked_mul(s[i])?;
                            sum.checked_add(if f.axes == 2 { v.checked_mul(s[j])? } else { v })
                        })?;
                        Some(result as i128)
                    })
                    .collect::<Option<Vec<_>>>()
            }};
        }
        let results = (|| match accumulator {
            Accumulator::I32 => calculate!(i32),
            Accumulator::I64 => calculate!(i64),
            Accumulator::I128 => calculate!(i128),
        })()
        .ok_or("moment arithmetic exceeds accumulator")?;
        let mut values = vec![];
        let mut rules = vec![];
        for (((name, r), (l, h)), result) in self.program.fields.iter().zip(intervals).zip(results)
        {
            values
                .push(i64::try_from(result).map_err(|_| format!("{name}: final sum outside i64"))?);
            let count = (n as u128).pow(r.axes.len() as u32);
            rules.push(
                if (l.min(0).unsigned_abs() as u128).saturating_mul(count) <= 1u128 << 63
                    && (h.max(0) as u128).saturating_mul(count) <= i64::MAX as u128
                {
                    PrefixRule::Uniform
                } else if l >= 0 || h <= 0 {
                    PrefixRule::Monotone
                } else {
                    r.mass(xs, center, result)
                        .ok_or_else(|| format!("{name}: ordered prefixes may overflow i64"))?
                },
            );
        }
        Ok(Decision {
            accumulator,
            center,
            rules,
            values,
        })
    }
}

impl Reduction {
    // A bounds sum |term|. Every prefix p satisfies |p|+|total-p| ≤ A.
    // Use the pointwise expansion before symmetry folding: x-y sums to
    // zero over pairs but a prefix can still overflow.
    fn mass(&self, xs: &[i64], center: i128, total: i128) -> Option<PrefixRule> {
        let terms = self.expand()?.terms;
        let degree = terms.keys().map(|&(i, j)| i.max(j)).max().unwrap_or(0);
        let mut sums = vec![0i128; degree + 1];
        sums[0] = xs.len() as i128;
        for &x in xs {
            let mut power = 1i128;
            for s in &mut sums[1..] {
                power = power.checked_mul((x as i128 - center).abs())?;
                *s = s.checked_add(power)?;
            }
        }
        let a = terms.iter().try_fold(0i128, |sum, (&(i, j), &c)| {
            let v = (c as i128).abs().checked_mul(sums[i])?;
            sum.checked_add(if self.axes.len() == 2 {
                v.checked_mul(sums[j])?
            } else {
                v
            })
        })?;
        let lower = total.checked_sub(a)? / 2;
        let upper = total.checked_add(a)? / 2;
        (lower >= i64::MIN as i128 && upper <= i64::MAX as i128)
            .then_some(PrefixRule::SignedMass { lower, upper })
    }
}

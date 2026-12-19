//! Preserve checked source operations separately from choosing a physical
//! accumulator for the algebraically equivalent moment calculation.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accumulator {
    I32,
    I64,
    I128,
}
impl Accumulator {
    fn choose(bound: u128) -> Self {
        if bound <= i32::MAX as u128 {
            Self::I32
        } else if bound <= i64::MAX as u128 {
            Self::I64
        } else {
            Self::I128
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::I128 => "i128",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrefixRule {
    Uniform,
    Monotone,
    SignedMass { lower: i128, upper: i128 },
    OrderedRows { lower: i128, upper: i128 },
}
#[derive(Debug)]
pub struct Decision {
    pub moments: Accumulator,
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
                writeln!(
                    text,
                    "Moments: {}, combine: {}, center = {}. Source intermediates fit i64.",
                    d.moments.name(),
                    d.accumulator.name(),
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
                        PrefixRule::OrderedRows { lower, upper } => {
                            format!("ordered row bounds [{lower}, {upper}]")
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
    fn widths(&self, n: usize, m: u128) -> (Accumulator, Accumulator) {
        let m = m.max(1);
        let n = n.max(1) as u128;
        let mut bound = n.saturating_mul(m.saturating_pow(self.max_power as u32));
        let moments = Accumulator::choose(bound);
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
        (moments, Accumulator::choose(bound))
    }

    fn sums(&self, xs: &[i64], center: i128, width: Accumulator) -> Option<Vec<i128>> {
        let mut sums = vec![0i128; self.max_power + 1];
        sums[0] = xs.len() as i128;
        if self.max_power == 0 {
            return Some(sums);
        }
        // The range scan proves n * max(1, |x-center|)^degree fits the
        // selected lane. Fixed small degrees let LLVM unroll the powers.
        macro_rules! narrow {
            ($ty:ty) => {{
                fn fill(xs: &[i64], center: i64, lanes: &mut [$ty]) {
                    for &x in xs {
                        let x = (x - center) as $ty;
                        let mut power = 1 as $ty;
                        for s in &mut *lanes {
                            power *= x;
                            *s += power;
                        }
                    }
                }
                let mut lanes = [0 as $ty; plan::MAX_DEGREE];
                let c = center as i64;
                match self.max_power {
                    1 => fill(xs, c, &mut lanes[..1]),
                    2 => fill(xs, c, &mut lanes[..2]),
                    3 => fill(xs, c, &mut lanes[..3]),
                    4 => fill(xs, c, &mut lanes[..4]),
                    d => fill(xs, c, &mut lanes[..d]),
                }
                for (s, lane) in sums[1..].iter_mut().zip(lanes) {
                    *s = lane as i128;
                }
            }};
        }
        match width {
            Accumulator::I32 => narrow!(i32),
            Accumulator::I64 => narrow!(i64),
            Accumulator::I128 => {
                for &x in xs {
                    let mut power = 1i128;
                    for s in &mut sums[1..] {
                        power = power.checked_mul(x as i128 - center)?;
                        *s = s.checked_add(power)?;
                    }
                }
            }
        }
        Some(sums)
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
        let (moments, accumulator) = self.widths(n, m);
        let intervals = self
            .program
            .fields
            .iter()
            .map(|(name, r)| {
                r.interval(lo, hi)
                    .ok_or_else(|| format!("{name}: source intermediate may overflow i64"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let s = self
            .sums(xs, center, moments)
            .ok_or("moment arithmetic exceeds i128")?;
        macro_rules! calculate {
            ($ty:ty) => {{
                self.fields
                    .iter()
                    .map(|f| {
                        let result = f.terms.iter().try_fold(0 as $ty, |sum, (&(i, j), &c)| {
                            let v = (c as $ty).checked_mul(s[i] as $ty)?;
                            sum.checked_add(if f.axes == 2 {
                                v.checked_mul(s[j] as $ty)?
                            } else {
                                v
                            })
                        })?;
                        Some(result as i128)
                    })
                    .collect::<Option<Vec<_>>>()
            }};
        }
        let results = match accumulator {
            Accumulator::I32 => calculate!(i32),
            Accumulator::I64 => calculate!(i64),
            Accumulator::I128 => calculate!(i128),
        }
        .ok_or("moment arithmetic exceeds accumulator")?;
        let mut values = vec![];
        let mut rules = vec![];
        for (((name, _), f), ((l, h), result)) in self
            .program
            .fields
            .iter()
            .zip(&self.fields)
            .zip(intervals.into_iter().zip(results))
        {
            values
                .push(i64::try_from(result).map_err(|_| format!("{name}: final sum outside i64"))?);
            let count = (n as u128).pow(f.axes as u32);
            rules.push(
                if (l.min(0).unsigned_abs() as u128).saturating_mul(count) <= 1u128 << 63
                    && (h.max(0) as u128).saturating_mul(count) <= i64::MAX as u128
                {
                    PrefixRule::Uniform
                } else if l >= 0 || h <= 0 {
                    PrefixRule::Monotone
                } else {
                    f.zero_rows(xs, center, m, &s, result)
                        .or_else(|| f.mass(xs, center, result))
                        .or_else(|| f.rows(xs, center, result))
                        .ok_or_else(|| format!("{name}: ordered prefixes may overflow i64"))?
                },
            );
        }
        Ok(Decision {
            moments,
            accumulator,
            center,
            rules,
            values,
        })
    }
}

impl plan::Field {
    // If all inner totals vanish, every row starts at zero. Bound the
    // outer coefficients once instead of evaluating them at every row.
    fn zero_rows(
        &self,
        xs: &[i64],
        center: i128,
        m: u128,
        sums: &[i128],
        total: i128,
    ) -> Option<PrefixRule> {
        if self.axes != 2 || total != 0 {
            return None;
        }
        let mut scales = [0u128; plan::MAX_DEGREE + 1];
        for (&(i, j), &c) in &self.pointwise {
            if *sums.get(j)? != 0 {
                return None;
            }
            scales[j] = scales[j]
                .checked_add((c.unsigned_abs() as u128).checked_mul(m.checked_pow(i as u32)?)?)?;
        }
        let mut bound = 0u128;
        for (j, scale) in scales.into_iter().enumerate() {
            if scale == 0 {
                continue;
            }
            let mut peak = 0u128;
            if j == 1 && m.checked_mul(xs.len() as u128)? <= i64::MAX as u128 {
                let mut sum = 0i64;
                for &v in xs {
                    sum += v - center as i64;
                    peak = peak.max(sum.unsigned_abs() as u128);
                }
            } else {
                let mut sum = 0i128;
                for &v in xs {
                    sum = sum.checked_add((v as i128 - center).checked_pow(j as u32)?)?;
                    peak = peak.max(sum.unsigned_abs());
                }
            }
            bound = bound.checked_add(scale.checked_mul(peak)?)?;
        }
        (bound <= i64::MAX as u128).then(|| PrefixRule::OrderedRows {
            lower: -(bound as i128),
            upper: bound as i128,
        })
    }
    // For P(x,y)=sum_j a_j(x)y^j, each partial row is a linear
    // combination of prefixes of y^j. Compute their extrema in input
    // order, before folding symmetric terms. The enclosure is exact for
    // a single inner power; several powers may attain extrema at different
    // positions, in which case replay remains available.
    fn rows(&self, xs: &[i64], center: i128, total: i128) -> Option<PrefixRule> {
        if self.axes != 2 {
            return None;
        }
        let mut columns = std::collections::BTreeMap::<usize, Vec<(usize, i128)>>::new();
        for (&(i, j), &c) in &self.pointwise {
            columns.entry(j).or_default().push((i, c as i128));
        }
        let mut bounds = Vec::with_capacity(columns.len());
        for (j, coefficients) in columns {
            let (mut sum, mut lo, mut hi) = (0i128, 0, 0);
            for &y in xs {
                let power = (y as i128 - center).checked_pow(j as u32)?;
                sum = sum.checked_add(power)?;
                lo = lo.min(sum);
                hi = hi.max(sum);
            }
            bounds.push((coefficients, lo, hi, sum));
        }
        let (mut base, mut lower, mut upper) = (0i128, 0, 0);
        for &x in xs {
            let (mut l, mut h) = (base, base);
            for (poly, lo, hi, sum) in &bounds {
                let a = poly.iter().try_fold(0i128, |a, &(i, c)| {
                    a.checked_add(c.checked_mul((x as i128 - center).checked_pow(i as u32)?)?)
                })?;
                let u = a.checked_mul(*lo)?;
                let v = a.checked_mul(*hi)?;
                l = l.checked_add(u.min(v))?;
                h = h.checked_add(u.max(v))?;
                base = base.checked_add(a.checked_mul(*sum)?)?;
            }
            lower = lower.min(l);
            upper = upper.max(h);
            if lower < i64::MIN as i128 || upper > i64::MAX as i128 {
                return None;
            }
        }
        (base == total).then_some(PrefixRule::OrderedRows { lower, upper })
    }

    // A bounds sum |term|. Every prefix p satisfies |p|+|total-p| ≤ A.
    // Use the pointwise expansion before symmetry folding: x-y sums to
    // zero over pairs but a prefix can still overflow.
    fn mass(&self, xs: &[i64], center: i128, total: i128) -> Option<PrefixRule> {
        let terms = &self.pointwise;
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
            sum.checked_add(if self.axes == 2 {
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

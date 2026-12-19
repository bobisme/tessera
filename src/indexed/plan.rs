use super::*;
use std::collections::BTreeMap;

pub(crate) type Terms = BTreeMap<(usize, usize), i64>;
// P(x+c,y+c) is independent of c iff (∂x+∂y)P vanishes.
// Check before symmetry folding: the proof is pointwise, not just a
// cancellation after summing over all pairs.
fn translation_invariant(terms: &Terms) -> bool {
    let mut derivative = BTreeMap::new();
    for (&(i, j), &c) in terms {
        if i > 0 {
            *derivative.entry((i - 1, j)).or_insert(0i128) += i as i128 * c as i128;
        }
        if j > 0 {
            *derivative.entry((i, j - 1)).or_insert(0i128) += j as i128 * c as i128;
        }
    }
    derivative.values().all(|&c| c == 0)
}

impl Reduction {
    // Validate the original expression, not its simplified polynomial.
    // A cancelled product or sum can still fail in the reference program.
    fn safe_interval(&self, lo: i64, hi: i64, n: usize) -> Option<()> {
        let mut ranges: Vec<(i64, i64)> = vec![];
        for &op in &self.nodes {
            let range = match op {
                Op::Read(_) => (lo, hi),
                Op::Add(a, b) => (
                    ranges[a].0.checked_add(ranges[b].0)?,
                    ranges[a].1.checked_add(ranges[b].1)?,
                ),
                Op::Sub(a, b) => (
                    ranges[a].0.checked_sub(ranges[b].1)?,
                    ranges[a].1.checked_sub(ranges[b].0)?,
                ),
                Op::Mul(a, b) => {
                    let ((l, h), (x, y)) = (ranges[a], ranges[b]);
                    let ends = [
                        l.checked_mul(x)?,
                        l.checked_mul(y)?,
                        h.checked_mul(x)?,
                        h.checked_mul(y)?,
                    ];
                    (*ends.iter().min()?, *ends.iter().max()?)
                }
            };
            ranges.push(range);
        }
        let (l, h) = *ranges.last()?;
        let bound = l.unsigned_abs().max(h.unsigned_abs()) as u128;
        (bound.checked_mul(n as u128)?.checked_mul(n as u128)? <= i64::MAX as u128).then_some(())
    }
}
pub(super) struct Polynomial {
    pub(super) terms: Terms,
    // Absolute bound before cancellation: scale * max(1,max |x|)^degree.
    scale: u128,
    degree: usize,
}
impl Reduction {
    pub(super) fn expand(&self) -> Option<Polynomial> {
        let mut polys: Vec<Polynomial> = Vec::new();
        for &op in &self.nodes {
            let mut terms = Terms::new();
            let (scale, degree) = match op {
                Op::Read(k) => {
                    terms.insert(if k == 0 { (1, 0) } else { (0, 1) }, 1);
                    (1, 1)
                }
                Op::Add(a, b) | Op::Sub(a, b) => {
                    let (l, r) = (&polys[a], &polys[b]);
                    terms = l.terms.clone();
                    for (&key, &c) in &r.terms {
                        let t = terms.entry(key).or_default();
                        *t = t.checked_add(if matches!(op, Op::Add(..)) { c } else { -c })?;
                    }
                    (l.scale + r.scale, l.degree.max(r.degree))
                }
                Op::Mul(a, b) => {
                    let (l, r) = (&polys[a], &polys[b]);
                    if l.degree + r.degree > 32 {
                        return None;
                    }
                    for (&(i, j), &c) in &l.terms {
                        for (&(k, h), &d) in &r.terms {
                            let t = terms.entry((i + k, j + h)).or_default();
                            *t = t.checked_add(c.checked_mul(d)?)?;
                        }
                    }
                    (l.scale * r.scale, l.degree + r.degree)
                }
            };
            if scale > i64::MAX as u128 {
                return None;
            }
            terms.retain(|_, v| *v != 0);
            polys.push(Polynomial {
                terms,
                scale,
                degree,
            });
        }
        polys.pop()
    }
}

pub(crate) struct Field {
    pub(crate) centered: bool,
    pub(crate) terms: Terms,
    pub(crate) axes: usize,
    pub(crate) degree: usize,
    pub(crate) scale: u128,
}

pub struct Plan<'a> {
    pub(super) program: &'a Program,
    pub(crate) fields: Vec<Field>,
    pub(crate) max_power: usize,
}

impl Program {
    pub fn plan(&self) -> Option<Plan<'_>> {
        let mut fields = vec![];
        let mut max_power = 0;
        for (_, r) in &self.fields {
            let p = r.expand()?;
            let centered = r.axes.len() == 2 && translation_invariant(&p.terms);
            let mut terms = Terms::new();
            for ((i, j), c) in p.terms {
                let key = if r.axes.len() == 2 {
                    (i.min(j), i.max(j))
                } else {
                    (i, j)
                };
                *terms.entry(key).or_default() += c;
            }
            terms.retain(|_, v| *v != 0);
            for &(i, j) in terms.keys() {
                max_power = max_power.max(i.max(j));
            }
            fields.push(Field {
                centered,
                axes: r.axes.len(),
                terms,
                degree: p.degree,
                scale: p.scale,
            });
        }
        Some(Plan {
            program: self,
            fields,
            max_power,
        })
    }
    pub fn run(&self, xs: &[i64]) -> Result<Vec<i64>, String> {
        match self
            .plan()
            .and_then(|p| p.fast(xs).or_else(|| p.centered(xs)))
        {
            Some(v) => Ok(v),
            None => self.reference(xs),
        }
    }
}

pub(super) fn magnitude(xs: &[i64]) -> u128 {
    xs.iter()
        .map(|x| x.unsigned_abs())
        .max()
        .unwrap_or(0)
        .max(1) as u128
}

pub(super) fn adjust(s: &mut [i64], x: i64, sign: i64) {
    s[0] += sign;
    let mut p = sign;
    for t in &mut s[1..] {
        p *= x;
        *t += p;
    }
}

impl Plan<'_> {
    /// Alternative when large absolute offsets defeat the ordinary guard.
    pub fn centered(&self, xs: &[i64]) -> Option<Vec<i64>> {
        if !self.fields.iter().all(|f| f.centered) {
            return None;
        }
        if xs.is_empty() {
            return Some(vec![0; self.fields.len()]);
        }
        let (lo, hi) = xs
            .iter()
            .fold((xs[0], xs[0]), |(l, h), &x| (l.min(x), h.max(x)));
        for (_, r) in &self.program.fields {
            r.safe_interval(lo, hi, xs.len())?;
        }
        let center = (lo as i128 + hi as i128) / 2;
        let mut sums = vec![0i128; self.max_power + 1];
        sums[0] = xs.len() as i128;
        for &x in xs {
            let mut power = 1i128;
            for sum in &mut sums[1..] {
                power = power.checked_mul(x as i128 - center)?;
                *sum = sum.checked_add(power)?;
            }
        }
        self.fields
            .iter()
            .map(|f| {
                let result = f.terms.iter().try_fold(0i128, |sum, (&(i, j), &c)| {
                    sum.checked_add((c as i128).checked_mul(sums[i])?.checked_mul(sums[j])?)
                })?;
                i64::try_from(result).ok()
            })
            .collect()
    }
    pub(crate) fn safe(&self, n: usize, m: u128) -> bool {
        self.fields.iter().all(|f| {
            f.scale
                .saturating_mul(m.saturating_pow(f.degree as u32))
                .saturating_mul((n as u128).saturating_pow(f.axes as u32))
                <= i64::MAX as u128
        })
    }
    pub(super) fn build(&self, xs: &[i64]) -> Vec<i64> {
        let mut s = vec![0; self.max_power + 1];
        for &x in xs {
            adjust(&mut s, x, 1)
        }
        s
    }
    pub(crate) fn finish(&self, s: &[i64]) -> Vec<i64> {
        self.fields
            .iter()
            .map(|f| {
                f.terms
                    .iter()
                    .map(|(&(i, j), &c)| c * s[i] * if f.axes == 2 { s[j] } else { 1 })
                    .sum()
            })
            .collect()
    }
    pub fn fast(&self, xs: &[i64]) -> Option<Vec<i64>> {
        self.safe(xs.len(), magnitude(xs))
            .then(|| self.finish(&self.build(xs)))
    }
    pub fn explain(&self) -> String {
        let mut out = format!(
            "Shared S0..S{}: Sk = sum of kth powers; S0 = length\n",
            self.max_power
        );
        for ((name, _), f) in self.program.fields.iter().zip(&self.fields) {
            let terms = f
                .terms
                .iter()
                .map(|(&(i, j), c)| {
                    if f.axes == 1 {
                        format!("{c}*S{i}")
                    } else {
                        format!("{c}*S{i}*S{j}")
                    }
                })
                .collect::<Vec<_>>();
            writeln!(
                out,
                "{name} = {} ; O(n^{}) → O(n); guard {}*M^{}*n^{} ≤ i64::MAX{}",
                if terms.is_empty() {
                    "0".into()
                } else {
                    terms.join(" + ").replace(" + -", " - ")
                },
                f.axes,
                f.scale,
                f.degree,
                f.axes,
                if f.centered {
                    "; (∂i + ∂j)P = 0: centered moments with checked interval guard"
                } else {
                    ""
                }
            )
            .unwrap();
        }
        out.push_str("M = max(1, max abs input); one range scan, one shared reduction. Failed guard: checked reference.");
        out
    }
    /// Standalone, specialized Rust. None requests reference replay.
    pub fn rust(&self) -> String {
        let mut code = format!(
            "pub fn kernel(xs:&[i64])->Option<[i64;{}]> {{\nlet n=xs.len() as u128;\nlet m=xs.iter().map(|x|x.unsigned_abs()).max().unwrap_or(0).max(1) as u128;\n",
            self.fields.len()
        );
        for f in &self.fields {
            writeln!(code,"if {}u128.checked_mul(m.checked_pow({})?)?.checked_mul(n.checked_pow({})?)? > i64::MAX as u128 {{return None;}}",f.scale,f.degree,f.axes).unwrap();
        }
        writeln!(
            code,
            "let mut s=[0i64;{}]; s[0]=xs.len() as i64;",
            self.max_power + 1
        )
        .unwrap();
        if self.max_power > 0 {
            writeln!(code, "for &x in xs {{let mut p=1i64;").unwrap();
            for i in 1..=self.max_power {
                writeln!(code, "p=p.wrapping_mul(x); s[{i}]=s[{i}].wrapping_add(p);").unwrap();
            }
            writeln!(code, "}}").unwrap();
        }
        code.push_str("Some([\n");
        for f in &self.fields {
            code.push_str("0i64");
            for (&(i, j), c) in &f.terms {
                write!(code, " + ({c}i64)*s[{i}]").unwrap();
                if f.axes == 2 {
                    write!(code, "*s[{j}]").unwrap();
                }
            }
            code.push_str(",\n");
        }
        code.push_str("])\n}\n");
        code
    }
}

//! Specialize a sliding pair reduction to a small integer alphabet.
use super::*;
mod emit;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Representation {
    Moments,
    Histogram,
    Lookup,
}
use Representation::*;

struct LookupTable {
    weights: Vec<usize>,
    values: Vec<i64>,
}

pub struct DomainPlan<'a> {
    program: &'a Program,
    width: usize,
    lo: i64,
    classes: Vec<usize>,
    // h[a][b] = f(a,b) + f(b,a), including the doubled diagonal.
    h: Vec<Vec<i64>>,
    table: Option<LookupTable>,
    moments: Option<WindowState<'a>>,
}

impl Reduction {
    fn point(&self, x: i64, y: i64) -> Option<i64> {
        let mut v = Vec::<i64>::with_capacity(self.nodes.len());
        for &op in &self.nodes {
            v.push(match op {
                Op::Read(k) => [x, y][k],
                Op::Add(i, j) => v[i].checked_add(v[j])?,
                Op::Sub(i, j) => v[i].checked_sub(v[j])?,
                Op::Mul(i, j) => v[i].checked_mul(v[j])?,
            });
        }
        v.pop()
    }
}

impl Program {
    /// The alphabet is a speculative optimization hint. Outliers replay
    /// the original windows, including the original failure order.
    pub fn domain_windows(&self, lo: i64, hi: i64, width: usize) -> Option<DomainPlan<'_>> {
        let [(_, r)] = self.fields.as_slice() else {
            return None;
        };
        if r.axes.len() != 2
            || !(1..=4096).contains(&width)
            || !(0..32).contains(&(hi as i128 - lo as i128))
        {
            return None;
        }
        let mut rows = vec![];
        let mut classes = vec![];
        let mut representatives = vec![];
        for x in lo..=hi {
            let mut row = vec![];
            for y in lo..=hi {
                let a = r.point(x, y)?;
                // Covers all source prefixes, the symmetric table and
                // every partial sum of the remove-then-insert algorithm.
                if a.unsigned_abs() as u128 * 2 * (width as u128).pow(2) > i64::MAX as u128 {
                    return None;
                }
                row.push(a.checked_add(r.point(y, x)?)?);
            }
            let id = rows.iter().position(|v| *v == row).unwrap_or_else(|| {
                representatives.push(classes.len());
                rows.push(row);
                rows.len() - 1
            });
            classes.push(id);
        }
        let h: Vec<Vec<i64>> = rows
            .iter()
            .map(|row| representatives.iter().map(|&i| row[i]).collect())
            .collect();
        let table = LookupTable::search(&h, width);
        Some(DomainPlan {
            program: self,
            width,
            lo,
            classes,
            h,
            table,
            moments: self.discover_windows(256),
        })
    }
}

fn normalize(row: &[i64]) -> Vec<usize> {
    let lo = *row.iter().min().unwrap();
    let values = row.iter().map(|x| x.abs_diff(lo)).collect::<Vec<_>>();
    let gcd = values
        .iter()
        .copied()
        .fold(0, |mut a, mut b| {
            while b != 0 {
                (a, b) = (b, a % b);
            }
            a
        })
        .max(1);
    values
        .into_iter()
        .map(|x| usize::try_from(x / gcd).unwrap_or(usize::MAX))
        .collect()
}

impl LookupTable {
    fn search(h: &[Vec<i64>], width: usize) -> Option<Self> {
        // Derive scalar projections from the interaction profiles, then
        // try positional encodings of class counts. Zero is the implicit
        // class because the total count is fixed.
        let n = h.len();
        let mut choices = h.iter().map(|row| normalize(row)).collect::<Vec<_>>();
        choices.push(normalize(&(0..n).map(|i| h[i][i]).collect::<Vec<_>>()));
        choices.push((0..n).collect());
        for radix in 2..=width + 1 {
            let mut weights = vec![0];
            for i in 1..n {
                weights.push(radix.saturating_pow((i - 1) as u32));
            }
            if weights[n - 1].saturating_mul(width) >= 8192 {
                break;
            }
            choices.push(weights);
            if n <= 2 {
                break;
            }
        }
        choices.sort_unstable_by(|a, b| a.iter().max().cmp(&b.iter().max()).then(a.cmp(b)));
        choices.dedup();
        let mut fuel = 2_000_000usize;
        for weights in choices {
            if weights.iter().max()?.saturating_mul(width) >= 8192 {
                break;
            }
            if let Some(values) = Self::verify(h, &weights, width, &mut fuel) {
                return Some(Self { weights, values });
            }
            if fuel == 0 {
                break;
            }
        }
        None
    }
    // Induct on prefix length. For each reachable scalar code retain its
    // score and the cross contribution of every possible next symbol.
    // Matching both makes every continuation agree. At the final depth
    // only scores matter. Collisions with different outcomes reject a map.
    fn verify(
        h: &[Vec<i64>],
        weights: &[usize],
        width: usize,
        fuel: &mut usize,
    ) -> Option<Vec<i64>> {
        let n = h.len();
        let stride = *weights.iter().max()?;
        let mut states = vec![Some((0i64, vec![0i64; n]))];
        for depth in 1..=width {
            let mut next = vec![None; depth * stride + 1];
            for (code, state) in states.into_iter().enumerate() {
                let Some((score, potential)) = state else {
                    continue;
                };
                for a in 0..n {
                    if *fuel < n {
                        *fuel = 0;
                        return None;
                    }
                    *fuel -= n;
                    let value = score + potential[a] + h[a][a] / 2;
                    let slot = &mut next[code + weights[a]];
                    let future = if depth == width {
                        vec![]
                    } else {
                        (0..n).map(|i| potential[i] + h[a][i]).collect()
                    };
                    let candidate = (value, future);
                    if let Some(known) = slot {
                        if *known != candidate {
                            return None;
                        }
                    } else {
                        *slot = Some(candidate);
                    }
                }
            }
            states = next;
        }
        Some(states.into_iter().map(|s| s.map_or(0, |p| p.0)).collect())
    }
}

impl DomainPlan<'_> {
    pub fn classes(&self) -> usize {
        self.h.len()
    }
    pub fn table_len(&self) -> Option<usize> {
        self.table.as_ref().map(|t| t.values.len())
    }
    pub fn candidates(&self) -> Vec<Representation> {
        let mut result = vec![Histogram];
        if self.table.is_some() {
            result.push(Lookup);
        }
        if self.moments.is_some() {
            result.push(Moments);
        }
        result
    }
    pub fn preferred(&self) -> Representation {
        if self.table.is_some() {
            Lookup
        } else if self
            .moments
            .as_ref()
            .is_some_and(|p| p.cost() <= 6 * self.classes() + 6)
        {
            Moments
        } else {
            Histogram
        }
    }
    pub fn explain(&self) -> String {
        let mut text = format!(
            "Width {} · {} values → {} interaction classes\n",
            self.width,
            self.classes.len(),
            self.classes()
        );
        if let Some(t) = &self.table {
            writeln!(
                text,
                "Lookup: class weights {:?}, {} entries",
                t.weights,
                t.values.len()
            )
            .unwrap();
        }
        if let Some(p) = &self.moments {
            writeln!(text, "Moments: {} changing sums", p.lanes()).unwrap();
        }
        write!(
            text,
            "Selected: {:?}; ordered fallback on a domain miss.",
            self.preferred()
        )
        .unwrap();
        text
    }
    pub fn windows(&self, xs: &[i64]) -> Result<Vec<i64>, String> {
        self.run(self.preferred(), xs)
    }
    pub fn run(&self, rep: Representation, xs: &[i64]) -> Result<Vec<i64>, String> {
        if rep == Moments {
            return self
                .moments
                .as_ref()
                .ok_or("moments unavailable")?
                .windows(xs, self.width);
        }
        if rep == Lookup && self.table.is_none() {
            return Err("lookup unavailable".into());
        }
        let w = self.width;
        if xs.len() < w {
            return Ok(vec![]);
        }
        if xs
            .iter()
            .any(|x| x.wrapping_sub(self.lo) as u64 >= self.classes.len() as u64)
        {
            return xs
                .windows(w)
                .enumerate()
                .map(|(i, x)| {
                    self.program
                        .reference(x)
                        .map(|v| v[0])
                        .map_err(|e| format!("window {i}: {e}"))
                })
                .collect();
        }
        let class = |x: i64| self.classes[(x - self.lo) as usize];
        let mut out = Vec::with_capacity(xs.len() - w + 1);
        if rep == Lookup {
            let t = self.table.as_ref().unwrap();
            let weight = |x| t.weights[class(x)];
            let mut code = xs[..w].iter().map(|&x| weight(x)).sum::<usize>();
            out.push(t.values[code]);
            for (&a, &b) in xs.iter().zip(&xs[w..]) {
                code = code - weight(a) + weight(b);
                out.push(t.values[code]);
            }
        } else {
            let mut counts = vec![0i64; self.h.len()];
            let contribution = |a: usize, c: &[i64]| {
                self.h[a][a] / 2 + self.h[a].iter().zip(c).map(|(x, y)| x * y).sum::<i64>()
            };
            let mut score = 0;
            for &x in &xs[..w] {
                let i = class(x);
                score += contribution(i, &counts);
                counts[i] += 1;
            }
            out.push(score);
            for (&old, &new) in xs.iter().zip(&xs[w..]) {
                let (a, b) = (class(old), class(new));
                if a != b {
                    counts[a] -= 1;
                    score -= contribution(a, &counts);
                    score += contribution(b, &counts);
                    counts[b] += 1;
                }
                out.push(score);
            }
        }
        Ok(out)
    }
}

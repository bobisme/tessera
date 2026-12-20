//! Learn a homogeneous divisor of symmetric pair interactions.
use super::*;
mod families;
mod router;
mod shared;
pub use families::FactorFamily;
pub use router::FactorRouter;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Factor(Vec<i64>);

#[derive(Debug, PartialEq, Eq)]
pub struct FactorFit {
    pub law: Conjecture,
    factor: Factor,
    // One entry per symmetric orbit (diagonal counted once).
    quotient: Terms,
}

#[derive(Debug, PartialEq, Eq)]
pub struct FactorSearch {
    pub observations: usize,
    pub fit: Option<FactorFit>,
}

/// Reusable interpolation systems in caller-specified order. No oracle
/// answers are retained between searches.
pub struct FactorIndex<'a> {
    degree: usize,
    systems: Vec<(&'a Factor, Result<Option<System>, String>)>,
}

struct System {
    queries: Vec<Vec<i64>>,
    keys: Vec<(usize, usize)>,
    rows: Vec<Equation>,
}

struct Equation {
    pivot: i128,
    // Observation weights followed by negated quotient contributions.
    // Preserve the dense solver's accumulation order for checked sums.
    weights: Vec<(usize, i128)>,
}

impl<'a> FactorIndex<'a> {
    /// Prepare once per library and total degree. Defer arithmetic errors
    /// until the affected system is actually reached with enough budget.
    pub fn new(factors: &[&'a Factor], degree: usize) -> Result<Self, String> {
        if degree > DEGREE || factors.iter().any(|f| f.0.len() - 1 > degree) {
            return Err("invalid total degree".into());
        }
        Ok(Self {
            degree,
            systems: factors.iter().map(|&f| (f, f.prepare(degree))).collect(),
        })
    }

    pub fn discover(
        &self,
        budget: usize,
        read: impl FnMut(&[i64]) -> Result<i64, String>,
    ) -> Result<FactorSearch, String> {
        let mut obs = Observations {
            read,
            budget,
            cache: BTreeMap::new(),
        };
        let mut fit = None;
        for (factor, system) in &self.systems {
            if budget < factor.required(self.degree) {
                continue;
            }
            let Some(system) = system.as_ref().map_err(Clone::clone)? else {
                continue;
            };
            fit = factor.solve(system, &mut obs)?;
            if fit.is_some() {
                break;
            }
        }
        Ok(FactorSearch {
            observations: obs.cache.len(),
            fit,
        })
    }
}

fn primitive(row: &mut [i128]) -> Option<()> {
    let mut g = 0;
    for x in row.iter() {
        let mut b = x.checked_abs()?;
        while b != 0 {
            (g, b) = (b, g % b);
        }
    }
    if g > 1 {
        for x in row {
            *x /= g;
        }
    }
    Some(())
}

// Replace row by a scalar multiple of its remainder after cancelling
// the pivot. Also used for polynomial pseudo-division (aligned tails).
fn eliminate(row: &mut [i128], base: &[i128], pivot: usize) -> Option<()> {
    let (a, b) = (row[pivot], base[pivot]);
    if a != 0 {
        for (x, y) in row.iter_mut().zip(base) {
            *x = x.checked_mul(b)?.checked_sub(y.checked_mul(a)?)?;
        }
        primitive(row)?;
    }
    Some(())
}

fn gcd(mut a: Vec<i128>, mut b: Vec<i128>) -> Option<Vec<i128>> {
    while !b.is_empty() {
        while a.len() >= b.len() {
            let offset = a.len() - b.len();
            // Scale the low coefficients too.
            let mut shifted = vec![0; offset];
            shifted.extend_from_slice(&b);
            eliminate(&mut a, &shifted, shifted.len() - 1)?;
            while a.last() == Some(&0) {
                a.pop();
            }
        }
        (a, b) = (b, a);
    }
    Some(a)
}

impl LawBook {
    /// Treat the entire book as one family. Shapes are already normalized
    /// for common exponent offset, stride and coefficient scale.
    pub fn common_factor(&self) -> Option<Factor> {
        let mut distinct = std::collections::BTreeSet::new();
        let mut common = vec![];
        for s in &self.0 {
            let d = s[0].0 + s[0].1;
            let mut row = vec![0i128; d + 1];
            for &(i, j, c) in s {
                if i + j != d {
                    return None;
                }
                row[i] += i128::from(c);
                row[j] += i128::from(c);
            }
            if row[0] == 0 {
                return None;
            }
            primitive(&mut row)?;
            if row[0] < 0 {
                for x in &mut row {
                    *x = -*x;
                }
            }
            if distinct.insert(row.clone()) {
                common = gcd(common, row)?;
            }
        }
        if distinct.len() < 2 || common.len() < 2 || !common.iter().eq(common.iter().rev()) {
            return None;
        }
        let sign = common[0].signum();
        Some(Factor(
            common
                .into_iter()
                .map(|x| i64::try_from(x * sign).ok())
                .collect::<Option<_>>()?,
        ))
    }
}

fn orbit(i: usize, j: usize) -> impl Iterator<Item = (usize, usize)> {
    std::iter::once((i, j)).chain((i != j).then_some((j, i)))
}

impl Factor {
    pub fn unit() -> Self {
        Self(vec![1])
    }
    /// Coefficient k multiplies x^(d-k) y^k.
    pub fn coefficients(&self) -> &[i64] {
        &self.0
    }

    fn expand(&self, q: &Terms) -> Option<Conjecture> {
        let mut terms = BTreeMap::new();
        for (&(i, j), &c) in q {
            for (a, b) in orbit(i, j) {
                for (k, &w) in self.0.iter().enumerate() {
                    let key = (a + self.0.len() - 1 - k, b + k);
                    if key.0 <= key.1 {
                        let v = terms.entry(key).or_insert(0i128);
                        *v = v.checked_add(i128::from(c) * i128::from(w))?;
                    }
                }
            }
        }
        let terms = terms
            .into_iter()
            .filter(|(_, v)| *v != 0)
            .map(|((i, j), v)| {
                if i == j && v % 2 != 0 {
                    return None;
                }
                Some(((i, j), i64::try_from(if i == j { v / 2 } else { v }).ok()?))
            })
            .collect::<Option<_>>()?;
        Some(Conjecture { terms })
    }

    /// Fit a symmetric residual through the requested total degree.
    /// Solve for twice the score, then reserve two independent checks.
    pub fn discover(
        &self,
        degree: usize,
        budget: usize,
        read: impl FnMut(&[i64]) -> Result<i64, String>,
    ) -> Result<FactorSearch, String> {
        Self::discover_any(&[self], degree, budget, read)
    }

    /// Try factors in order with one shared observation budget. Append
    /// `Factor::unit()` to allow a general polynomial as the last resort.
    /// The first fit is still a conjecture requiring source verification.
    pub fn discover_any(
        factors: &[&Self],
        degree: usize,
        budget: usize,
        read: impl FnMut(&[i64]) -> Result<i64, String>,
    ) -> Result<FactorSearch, String> {
        if degree > DEGREE || factors.iter().any(|f| f.0.len() - 1 > degree) {
            return Err("invalid total degree".into());
        }
        let mut obs = Observations {
            read,
            budget,
            cache: BTreeMap::new(),
        };
        let mut fit = None;
        for factor in factors {
            if budget < factor.required(degree) {
                continue;
            }
            let Some(system) = factor.prepare(degree)? else {
                continue;
            };
            fit = factor.solve(&system, &mut obs)?;
            if fit.is_some() {
                break;
            }
        }
        Ok(FactorSearch {
            observations: obs.cache.len(),
            fit,
        })
    }

    fn required(&self, degree: usize) -> usize {
        (0..=degree - (self.0.len() - 1))
            .map(|n| n / 2 + 1)
            .sum::<usize>()
            + 2
    }

    fn prepare(&self, degree: usize) -> Result<Option<System>, String> {
        let mut builder = Builder::new(self, degree);
        for xs in grid() {
            if let Some((k, row)) = builder.reduce(&xs)? {
                builder.rows[k] = Some(row);
                builder.queries.push(xs);
                if builder.full() {
                    break;
                }
            }
        }
        Ok(builder.finish())
    }
}

struct Builder<'a> {
    factor: &'a Factor,
    keys: Vec<(usize, usize)>,
    rows: Vec<Option<Vec<i128>>>,
    queries: Vec<Vec<i64>>,
}
impl<'a> Builder<'a> {
    fn new(factor: &'a Factor, degree: usize) -> Self {
        let d = factor.0.len() - 1;
        let keys = (0..=degree - d)
            .flat_map(|n| (0..=n / 2).map(move |i| (i, n - i)))
            .collect::<Vec<_>>();
        let n = keys.len();
        Self {
            factor,
            keys,
            rows: vec![None; n],
            queries: vec![],
        }
    }
    fn full(&self) -> bool {
        self.queries.len() == self.keys.len()
    }
    fn reduce(&self, xs: &[i64]) -> Result<Option<(usize, Vec<i128>)>, String> {
        let d = self.factor.0.len() - 1;
        let n = self.keys.len();
        let moment = |k: usize| {
            xs.iter()
                .map(|&v| i128::from(v).pow(k as u32))
                .sum::<i128>()
        };
        let mut row = vec![];
        for &(i, j) in &self.keys {
            let mut v = 0;
            for (a, b) in orbit(i, j) {
                for (k, &w) in self.factor.0.iter().enumerate() {
                    v += i128::from(w) * moment(a + d - k) * moment(b + k);
                }
            }
            row.push(v);
        }
        // Track the RHS as a linear combination of observations,
        // so dependent rows cost no oracle calls.
        row.resize(2 * n, 0);
        row[n + self.queries.len()] = 1;
        for k in 0..n {
            if row[k] == 0 {
                continue;
            }
            if let Some(base) = &self.rows[k] {
                eliminate(&mut row, base, k).ok_or("elimination overflow")?;
            } else {
                return Ok(Some((k, row)));
            }
        }
        Ok(None)
    }
    fn finish(self) -> Option<System> {
        if !self.full() {
            return None;
        }
        let Self {
            rows,
            keys,
            queries,
            ..
        } = self;
        let n = keys.len();
        let rows = rows
            .into_iter()
            .enumerate()
            .map(|(k, row)| {
                let row = row.unwrap();
                let weights = row[n..]
                    .iter()
                    .copied()
                    .chain(row[..n].iter().copied())
                    .enumerate()
                    .filter(|&(i, w)| w != 0 && i != n + k)
                    .collect();
                Equation {
                    pivot: row[k],
                    weights,
                }
            })
            .collect();
        Some(System {
            queries,
            keys,
            rows,
        })
    }
}

impl Factor {
    fn solve<F: FnMut(&[i64]) -> Result<i64, String>>(
        &self,
        system: &System,
        obs: &mut Observations<F>,
    ) -> Result<Option<FactorFit>, String> {
        let Some(fit) = self.interpolate(system, obs)? else {
            return Ok(None);
        };
        for xs in [&[1, -3, 2][..], &[2, 2, -1, 0]] {
            if obs.cache.len() == obs.budget && !obs.cache.contains_key(xs) {
                return Ok(None);
            }
            if fit.law.predict(xs) != Some(obs.get(xs)?) {
                return Ok(None);
            }
        }
        if obs
            .cache
            .iter()
            .any(|(xs, &y)| fit.law.predict(xs) != Some(y.into()))
        {
            return Ok(None);
        }
        Ok(Some(fit))
    }

    fn interpolate<F: FnMut(&[i64]) -> Result<i64, String>>(
        &self,
        system: &System,
        obs: &mut Observations<F>,
    ) -> Result<Option<FactorFit>, String> {
        let n = system.keys.len();
        // At most 36 symmetric monomials through degree ten.
        let mut values = [0i128; 72];
        for (i, xs) in system.queries.iter().enumerate() {
            if obs.cache.len() == obs.budget && !obs.cache.contains_key(xs) {
                return Ok(None);
            }
            values[i] = 2 * obs.get(xs)?;
        }
        let mut q = Terms::new();
        for k in (0..n).rev() {
            let r = &system.rows[k];
            let v = r
                .weights
                .iter()
                .try_fold(0i128, |s, &(i, w)| s.checked_add(w.checked_mul(values[i])?))
                .ok_or("back substitution overflow")?;
            if v.checked_rem(r.pivot) != Some(0) {
                return Ok(None);
            }
            let Ok(c) = i64::try_from(v / r.pivot) else {
                return Ok(None);
            };
            if c != 0 {
                values[n + k] = -i128::from(c);
                q.insert(system.keys[k], c);
            }
        }
        let Some(law) = self.expand(&q) else {
            return Ok(None);
        };
        Ok(Some(FactorFit {
            law,
            factor: self.clone(),
            quotient: q,
        }))
    }
}

fn grid() -> impl Iterator<Item = Vec<i64>> {
    const VALUES: [i64; 11] = [0, 1, -1, 2, -2, 3, -3, 4, -4, 5, -5];
    VALUES.into_iter().enumerate().flat_map(|(end, y)| {
        VALUES[..=end]
            .iter()
            .map(move |&x| if x == y { vec![x] } else { vec![x, y] })
    })
}

impl FactorFit {
    pub fn factor(&self) -> &Factor {
        &self.factor
    }
    /// Coefficients of x^i y^j and its reflection, counted once for i=j.
    pub fn quotient(&self) -> impl Iterator<Item = (usize, usize, i64)> + '_ {
        self.quotient.iter().map(|(&(i, j), &c)| (i, j, c))
    }
    /// Check the learned product itself alongside the compiled moment law.
    pub fn lean(&self, p: &Program) -> Result<String, String> {
        let mut text = self.law.lean(p)?;
        let poly = |terms: Vec<_>| {
            if terms.is_empty() {
                "0".to_string()
            } else {
                terms.join(" + ")
            }
        };
        let term = |i: usize, j: usize, c: i64| format!("({c}) * x ^ {i} * y ^ {j}");
        let f = &self.factor.0;
        let factor = poly(
            f.iter()
                .enumerate()
                .map(|(k, &c)| term(f.len() - 1 - k, k, c))
                .collect(),
        );
        let residual = poly(
            self.quotient
                .iter()
                .flat_map(|(&(i, j), &c)| orbit(i, j).map(move |(a, b)| term(a, b, c)))
                .collect(),
        );
        text += &format!(
            "\nnamespace Indexed.Discovery\nset_option maxRecDepth 4096\ntheorem factored (x y : Int) : target x y + target y x = ({factor}) * ({residual}) := by\n  unfold target\n  grind\n#print axioms factored\nend Indexed.Discovery\n"
        );
        Ok(text)
    }
}

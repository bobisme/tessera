//! Find the formula with the smallest integer coefficients that explains
//! a few answers. No training data and no assumed family.
//!
//! An answer F(xs) = sum c(i,j) S(i) S(j) is one linear equation in the
//! unknown c. The integer vectors that satisfy every equation so far form a
//! lattice. Each answer removes one dimension, and lattice reduction keeps the
//! remaining basis short. Answers to large inputs have many digits, so small
//! wrong coefficients seldom satisfy even one of them by accident.
//!
//! The shortest vector is only a guess. It is returned once it has predicted
//! answers that would have told it apart from its rivals.
use super::*;

/// Predictions must be able to separate rivals by this many bits in total.
const EVIDENCE: u32 = 20;
/// Enough for exact 128-bit products of the largest powers.
const REACH: i64 = 512;

/// Rows are coefficient vectors followed by a marker. A formula has marker 1,
/// and a difference between two formulas has marker 0.
struct Lattice {
    basis: Vec<Vec<i128>>,
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

impl Lattice {
    fn new(unknowns: usize) -> Self {
        let basis = (0..=unknowns)
            .map(|i| (0..=unknowns).map(|j| i128::from(i == j)).collect())
            .collect();
        Self { basis }
    }

    /// Lenstra–Lenstra–Lovász reduction in floating point. All changes to the
    /// basis are exact integer row operations, so rounding can only make the
    /// result longer. Each row is measured with `weight` times its residual
    /// on `equation` appended. The measure must be linear in the row, or the
    /// stored Gram–Schmidt data stops describing the rows.
    fn reduce(&mut self, equation: Option<&[i128]>, weight: f64) -> Option<()> {
        let n = self.basis.len();
        let measure = |row: &Vec<i128>| -> Option<Vec<f64>> {
            let mut v: Vec<_> = row.iter().map(|&c| c as f64).collect();
            if let Some(equation) = equation {
                v.push(residual(equation, row)? as f64 * weight);
            }
            Some(v)
        };
        let mut rows = self.basis.iter().map(measure).collect::<Option<Vec<_>>>()?;
        let mut mu = vec![vec![0.0f64; n]; n];
        let mut r = vec![vec![0.0f64; n]; n];
        let orthogonalize =
            |k: usize, rows: &[Vec<f64>], mu: &mut [Vec<f64>], r: &mut [Vec<f64>]| {
                for j in 0..=k {
                    let mut s = dot(&rows[k], &rows[j]);
                    for i in 0..j {
                        s -= mu[j][i] * r[k][i];
                    }
                    r[k][j] = s;
                    if j < k {
                        mu[k][j] = s / r[j][j];
                    }
                }
                r[k][k] > 0.0 // Otherwise rounding lost this row.
            };
        let mut k = 0;
        // Rounding could cycle. A stopped reduction is still a valid basis.
        let mut fuel = 200 * n * n;
        while k < n && fuel > 0 {
            fuel -= 1;
            for _ in 0..16 {
                if !orthogonalize(k, &rows, &mut mu, &mut r) {
                    return None;
                }
                let mut changed = false;
                for j in (0..k).rev() {
                    // Rounding exact halves would flip the sign forever.
                    if mu[k][j].abs() < 0.501 {
                        continue;
                    }
                    let q = mu[k][j].round();
                    changed = true;
                    mu[k][j] -= q;
                    for i in 0..j {
                        mu[k][i] -= q * mu[j][i];
                    }
                    let (head, tail) = self.basis.split_at_mut(k);
                    for (a, b) in tail[0].iter_mut().zip(&head[j]) {
                        *a = a.checked_sub((q as i128).checked_mul(*b)?)?;
                    }
                }
                if !changed {
                    break;
                }
                rows[k] = measure(&self.basis[k])?;
            }
            // The last pass may have changed the row.
            if !orthogonalize(k, &rows, &mut mu, &mut r) {
                return None;
            }
            if k > 0 && r[k][k] < (0.99 - mu[k][k - 1] * mu[k][k - 1]) * r[k - 1][k - 1] {
                self.basis.swap(k, k - 1);
                rows.swap(k, k - 1);
                k -= 1;
            } else {
                k += 1;
            }
        }
        Some(())
    }

    /// Values of one equation on every basis row.
    fn residuals(&self, equation: &[i128]) -> Option<Vec<i128>> {
        self.basis
            .iter()
            .map(|row| residual(equation, row))
            .collect()
    }

    /// Keep exactly the vectors that satisfy the equation.
    fn require(&mut self, equation: &[i128]) -> Option<()> {
        let bits = |v: &[i128]| {
            128 - v
                .iter()
                .map(|w| w.unsigned_abs())
                .max()
                .unwrap()
                .leading_zeros()
        };
        // Bring in the digits of the equation from the top, so every number
        // stays small enough for floating point.
        let mut scale = 16 - i32::try_from(bits(&self.residuals(equation)?)).ok()?;
        loop {
            let residuals = self.residuals(equation)?;
            let broken = residuals.iter().filter(|w| **w != 0).count();
            if broken == 0 {
                return Some(());
            }
            if broken == 1 {
                // The other rows span every solution.
                let at = residuals.iter().position(|w| *w != 0).unwrap();
                self.basis.remove(at);
                return self.reduce(None, 0.0);
            }
            if scale > 60 {
                return None;
            }
            let weight = f64::from(scale).exp2();
            self.reduce(Some(equation), weight)?;
            scale += 8;
        }
    }

    fn shortest(&self) -> Option<Vec<i128>> {
        let n = self.basis.first()?.len() - 1;
        let row = self
            .basis
            .iter()
            .filter(|row| row[n].abs() == 1)
            .min_by_key(|row| row.iter().map(|c| c.saturating_mul(*c)).sum::<i128>())?;
        Some(row[..n].iter().map(|c| c * row[n]).collect())
    }
}

fn residual(equation: &[i128], row: &[i128]) -> Option<i128> {
    equation
        .iter()
        .zip(row)
        .try_fold(0i128, |s, (a, b)| s.checked_add(a.checked_mul(*b)?))
}

/// Distinct short arrays with entries up to `reach`.
struct Inputs {
    state: u64,
    seen: std::collections::BTreeSet<Vec<i64>>,
}

impl Inputs {
    fn below(&mut self, n: u64) -> u64 {
        // splitmix64
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % n
    }

    /// None once this reach has no new arrays to offer.
    fn next(&mut self, reach: i64) -> Option<Vec<i64>> {
        for _ in 0..1000 {
            let n = 2 + self.below(2);
            let mut xs: Vec<_> = (0..n)
                .map(|_| self.below(2 * reach as u64 + 1) as i64 - reach)
                .collect();
            xs.sort_unstable();
            if self.seen.insert(xs.clone()) {
                return Some(xs);
            }
        }
        None
    }
}

impl Conjecture {
    /// Search without a law book. Inputs hold two or three integers no larger
    /// than `reach` in magnitude. A failed evaluation counts as an
    /// observation and makes later inputs smaller.
    pub fn shortest(
        budget: usize,
        reach: i64,
        mut read: impl FnMut(&[i64]) -> Result<i64, String>,
    ) -> Result<LawSearch, String> {
        let shapes: Vec<_> = (0..=DEGREE)
            .flat_map(|d| (0..=d / 2).map(move |i| (i, d - i)))
            .collect();
        let mut report = LawSearch {
            conjecture: None,
            observations: 0,
            transferred: false,
            composition: None,
            homogeneous_degree: None,
            rejected: 0,
            witness: None,
        };
        let mut lattice = Lattice::new(shapes.len());
        let mut inputs = Inputs {
            state: 0,
            seen: Default::default(),
        };
        let mut largest = reach.clamp(1, REACH);
        // At degree ten this usually still fits in Int.
        let mut reach = largest.min(47);
        let mut guess: Option<Conjecture> = None;
        let mut evidence = 0;
        while report.observations < budget {
            let Some(xs) = inputs.next(reach) else {
                break;
            };
            report.observations += 1;
            let value = match read(&xs) {
                Ok(value) => value,
                Err(error) => {
                    if reach == 1 {
                        return Err(error);
                    }
                    largest = reach - 1;
                    reach = (reach / 2).max(1);
                    continue;
                }
            };
            let used = 64 - value.unsigned_abs().leading_zeros();
            let room = f64::from(56u32.saturating_sub(used)) / DEGREE as f64;
            reach = ((reach as f64 * room.exp2()) as i64).clamp(1, largest);

            let sum = |k: usize| {
                xs.iter()
                    .map(|&x| i128::from(x).pow(k as u32))
                    .sum::<i128>()
            };
            let mut equation: Vec<_> = shapes.iter().map(|&(i, j)| sum(i) * sum(j)).collect();
            equation.push(-i128::from(value));

            if let Some(law) = &guess {
                match law.predict(&xs) {
                    Some(expected) if expected == i128::from(value) => {
                        // How far apart the remaining rivals' answers were.
                        let Some(spread) = lattice.residuals(&equation) else {
                            break;
                        };
                        let spread = spread.iter().map(|w| w.unsigned_abs()).max().unwrap_or(0);
                        evidence += 128 - spread.leading_zeros();
                        if evidence >= EVIDENCE {
                            report.conjecture = guess;
                            return Ok(report);
                        }
                    }
                    expected => {
                        report.rejected += 1;
                        report.witness = Some((xs.clone(), value, expected.unwrap_or(i128::MAX)));
                        evidence = 0;
                    }
                }
            }
            if lattice.require(&equation).is_none() {
                break;
            }
            let next = lattice.shortest().and_then(|c| {
                let terms = shapes.iter().zip(c).filter(|(_, c)| *c != 0);
                let terms = terms.map(|(&k, c)| Some((k, i64::try_from(c).ok()?)));
                Some(Conjecture {
                    terms: terms.collect::<Option<Terms>>()?,
                })
            });
            if next != guess {
                evidence = 0;
            }
            guess = next;
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(source: &str, reach: i64, budget: usize) -> LawSearch {
        let p = Program::parse(source).unwrap();
        let search =
            Conjecture::shortest(budget, reach, |xs| p.reference(xs).map(|v| v[0])).unwrap();
        if let Some(law) = &search.conjecture {
            assert!(law.matches(&p), "{source}: {}", law.formula());
        }
        println!("{source}: {} {:?}", search.observations, search.conjecture);
        search
    }

    #[test]
    fn short_formulas_need_few_answers() {
        for source in [
            "f(x) ← ∑i,j (x[i]-x[j])²",
            "f(x) ← ∑i,j x[i]-x[j]",
            "f(x) ← ∑i,j x[i]²*x[j]²*x[i]²*x[j]²*x[i]²-x[i]*x[j]+x[j]",
        ] {
            let search = found(source, 500, 11);
            assert!(search.conjecture.is_some(), "{source}");
        }
    }

    #[test]
    fn a_formula_outside_the_space_is_not_returned() {
        let search = found("f(x) ← ∑i,j x[i]²*x[i]²*x[i]²*x[j]²*x[j]²*x[j]²", 500, 64);
        assert!(search.conjecture.is_none() && search.rejected > 0);
    }

    #[test]
    fn reduction_keeps_every_solution() {
        // 3a + 5b = 7 has the solutions (4, -1) + t(5, -3).
        let mut lattice = Lattice::new(2);
        lattice.require(&[3, 5, -7]).unwrap();
        assert_eq!(lattice.basis.len(), 2);
        assert_eq!(lattice.shortest().unwrap(), [-1, 2]);
    }
}

//! Adaptive identification in the span of at most two learned patterns.
use super::*;
use std::collections::BTreeSet;

#[derive(Debug, PartialEq, Eq)]
pub struct Probe {
    pub input: Vec<i64>,
    pub answer: i64,
    /// Unknown before both integer multipliers can be fitted.
    pub remaining: Option<usize>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ExperimentResult {
    pub probes: Vec<Probe>,
    /// Uniqueness here is relative to the search grammar, never a proof.
    pub conjecture: Option<Conjecture>,
}

pub struct Experiment<'a> {
    patterns: &'a [(Conjecture, Signature)],
    inputs: Vec<Vec<i64>>,
    seeds: [Vec<i64>; 2],
}

fn inputs() -> Vec<Vec<i64>> {
    fn extend(prefix: &mut Vec<i64>, out: &mut Vec<Vec<i64>>) {
        if prefix.len() >= 2 {
            out.push(prefix.clone());
        }
        if prefix.len() < 4 {
            for x in prefix.last().copied().unwrap_or(-3)..=3 {
                prefix.push(x);
                extend(prefix, out);
                prefix.pop();
            }
        }
    }
    let mut out = vec![];
    extend(&mut vec![], &mut out);
    out.sort_by_key(|xs| (xs.len(), xs.iter().map(|x| x.abs()).max()));
    out
}

fn independent(a: &[i64], b: &[i64]) -> bool {
    // Each pattern has a distinct direction in this two-query plane.
    let mut seen = BTreeSet::new();
    for (&x, &y) in a.iter().zip(b) {
        let (mut u, mut v) = (x.unsigned_abs(), y.unsigned_abs());
        while v != 0 {
            (u, v) = (v, u % v);
        }
        if u == 0 {
            return false;
        }
        let sign = if x < 0 || (x == 0 && y < 0) {
            -1i128
        } else {
            1
        };
        if !seen.insert((sign * x as i128 / u as i128, sign * y as i128 / u as i128)) {
            return false;
        }
    }
    true
}

impl LawPairs<'_> {
    /// Precompute the same opening questions for both policies. Reject
    /// books where the pool cannot identify all pairs of multipliers.
    pub fn experiment(&self) -> Result<Experiment<'_>, String> {
        if !(2..=128).contains(&self.patterns()) {
            return Err("expected 2–128 patterns".into());
        }
        let mut inputs = inputs();
        let mut rows = inputs
            .iter()
            .map(|x| {
                self.entries
                    .iter()
                    .map(|(p, _)| p.predict(x).and_then(|v| i64::try_from(v).ok()))
                    .collect::<Option<Vec<_>>>()
            })
            .collect::<Option<Vec<_>>>()
            .ok_or("pattern predictions exceed i64")?;
        let (i, j) = (1..rows.len())
            .find_map(|j| {
                (0..j)
                    .find(|&i| independent(&rows[i], &rows[j]))
                    .map(|i| (i, j))
            })
            .ok_or("no two probes separate the pattern directions")?;
        let second = inputs.remove(j);
        let first = inputs.remove(i);
        let b = rows.remove(j);
        let a = rows.remove(i);
        // Strong fixed control: pre-rank by how evenly individual
        // patterns split. Adaptive search changes this order after fitting.
        let mut ranked = inputs
            .into_iter()
            .zip(rows)
            .map(|(x, row)| (collision_score(row.into_iter().map(i128::from)), x))
            .collect::<Vec<_>>();
        ranked.sort_by_key(|(score, _)| *score);
        let inputs = std::iter::once(first)
            .chain([second])
            .chain(ranked.into_iter().map(|(_, x)| x))
            .collect();
        Ok(Experiment {
            patterns: &self.entries,
            inputs,
            seeds: [a, b],
        })
    }
}

// With uniform priors, sum of squared bucket sizes divided by the
// number of candidates is the expected number left after asking.
fn collision_score(values: impl Iterator<Item = i128>) -> usize {
    let mut counts = BTreeMap::new();
    let mut score = 0;
    for v in values {
        let n = counts.entry(v).or_insert(0usize);
        score += 2 * *n + 1;
        *n += 1;
    }
    score
}

impl Experiment<'_> {
    fn fit(&self, y: [i64; 2]) -> Vec<Conjecture> {
        let mut unique = BTreeSet::new();
        let det =
            |a: [i64; 2], b: [i64; 2]| a[0] as i128 * b[1] as i128 - a[1] as i128 * b[0] as i128;
        let column = |i: usize| [self.seeds[0][i], self.seeds[1][i]];
        for j in 1..self.patterns.len() {
            for i in 0..j {
                let (a, b) = (column(i), column(j));
                let (d, u, v) = (det(a, b), det(y, b), det(a, y));
                if u % d != 0 || v % d != 0 {
                    continue;
                }
                let (Ok(u), Ok(v)) = (i64::try_from(u / d), i64::try_from(v / d)) else {
                    continue;
                };
                // Allow a zero multiplier. Distinct decompositions can
                // represent exactly the same polynomial, so merge them.
                let mut terms = BTreeMap::new();
                for (c, k) in [(u, i), (v, j)] {
                    for (&key, &w) in &self.patterns[k].0.terms {
                        *terms.entry(key).or_insert(0i128) += c as i128 * w as i128;
                    }
                }
                let law = terms
                    .into_iter()
                    .filter(|(_, v)| *v != 0)
                    .map(|(k, v)| Some((k, i64::try_from(v).ok()?)))
                    .collect::<Option<Terms>>();
                if let Some(law) = law {
                    unique.insert(law);
                }
            }
        }
        unique
            .into_iter()
            .map(|terms| Conjecture { terms })
            .collect()
    }
    pub fn active(
        &self,
        budget: usize,
        read: impl FnMut(&[i64]) -> Result<i64, String>,
    ) -> Result<ExperimentResult, String> {
        self.run(budget, read, true)
    }
    pub fn fixed(
        &self,
        budget: usize,
        read: impl FnMut(&[i64]) -> Result<i64, String>,
    ) -> Result<ExperimentResult, String> {
        self.run(budget, read, false)
    }
    /// Challenge a unique opening fit on the highest-ranked unused input.
    /// Withhold the conjecture if the budget cannot cover this third probe.
    /// A passing challenge is still only observational evidence.
    pub fn challenged(
        &self,
        budget: usize,
        mut read: impl FnMut(&[i64]) -> Result<i64, String>,
    ) -> Result<ExperimentResult, String> {
        let mut result = self.active(budget, &mut read)?;
        if result.probes.len() == 2
            && let Some(law) = result.conjecture.take()
        {
            if budget < 3 {
                return Ok(result);
            }
            let input = &self.inputs[2];
            let answer = read(input)?;
            let agrees = law.predict(input) == Some(answer.into());
            result.probes.push(Probe {
                input: input.clone(),
                answer,
                remaining: Some(usize::from(agrees)),
            });
            result.conjecture = agrees.then_some(law);
        }
        Ok(result)
    }
    fn run(
        &self,
        budget: usize,
        mut read: impl FnMut(&[i64]) -> Result<i64, String>,
        active: bool,
    ) -> Result<ExperimentResult, String> {
        let mut probes = vec![];
        for x in self.inputs[..2].iter().take(budget) {
            probes.push(Probe {
                input: x.clone(),
                answer: read(x)?,
                remaining: None,
            });
        }
        if probes.len() < 2 {
            return Ok(ExperimentResult {
                probes,
                conjecture: None,
            });
        }
        let mut laws = self.fit([probes[0].answer, probes[1].answer]);
        probes[1].remaining = Some(laws.len());
        let mut pool = self.inputs[2..].iter().collect::<Vec<_>>();
        while laws.len() > 1 && probes.len() < budget && !pool.is_empty() {
            let mut best = 0;
            if active {
                let mut score = laws.len() * laws.len();
                for (k, x) in pool.iter().enumerate() {
                    // i64 coefficients, ≤36 products, degree ≤10,
                    // ≤4 readings with magnitude ≤3 fit in i128.
                    let cost = collision_score(laws.iter().map(|l| l.predict(x).unwrap()));
                    if cost < score {
                        best = k;
                        score = cost;
                    }
                    if score == laws.len() {
                        break;
                    }
                }
                if score == laws.len() * laws.len() {
                    break;
                }
            }
            let x = pool.remove(best);
            let answer = read(x)?;
            laws.retain(|l| l.predict(x) == Some(answer.into()));
            probes.push(Probe {
                input: x.clone(),
                answer,
                remaining: Some(laws.len()),
            });
        }
        Ok(ExperimentResult {
            probes,
            conjecture: if laws.len() == 1 { laws.pop() } else { None },
        })
    }
}

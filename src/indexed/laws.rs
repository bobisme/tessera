//! Infer identities from evaluations without access to syntax or coefficients.
use super::{Program, plan::Terms};
use std::collections::BTreeMap;
mod evidence;

const DEGREE: usize = 10;
type Shape = Vec<(usize, usize, i64)>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conjecture {
    terms: Terms,
}

#[derive(Default)]
pub struct LawBook(Vec<Shape>);

pub struct LawSearch {
    pub conjecture: Option<Conjecture>,
    pub observations: usize,
    pub transferred: bool,
    pub rejected: usize,
    pub witness: Option<(Vec<i64>, i64, i128)>,
}

struct Observations<F> {
    read: F,
    cache: BTreeMap<Vec<i64>, i64>,
    budget: usize,
}

impl<F: FnMut(&[i64]) -> Result<i64, String>> Observations<F> {
    fn get(&mut self, xs: &[i64]) -> Result<i128, String> {
        if let Some(&v) = self.cache.get(xs) {
            return Ok(v.into());
        }
        if self.cache.len() == self.budget {
            return Err("observation budget exhausted".into());
        }
        let v = (self.read)(xs)?;
        self.cache.insert(xs.to_vec(), v);
        Ok(v.into())
    }
    // Isolate the effect of a pair, removing both self contributions.
    fn cross(&mut self, x: i64, y: i64) -> Result<i128, String> {
        Ok(self.get(&[x, y])? - self.get(&[x])? - self.get(&[y])?)
    }
    fn interpolate(&mut self, d: usize) -> Result<Option<Conjecture>, String> {
        // Mixed forward differences in the binomial basis, converted
        // exactly to monomials with common denominator d!.
        let mut grid = [[0i128; DEGREE + 1]; DEGREE + 1];
        for i in 0..=d {
            for j in i..=d - i {
                let value = self.cross(i as i64, j as i64)?;
                grid[i][j] = value;
                grid[j][i] = value;
            }
        }
        let mut falling = vec![vec![1i128]];
        for k in 0..d {
            let mut next = vec![0; k + 2];
            for (i, &c) in falling[k].iter().enumerate() {
                next[i] -= k as i128 * c;
                next[i + 1] += c;
            }
            falling.push(next);
        }
        let fact = |n: usize| (1..=n as i128).product::<i128>();
        let denom = fact(d);
        let mut coeff = BTreeMap::new();
        for a in 0..=d {
            let mut line = grid[0];
            for b in 0..=d - a {
                let c = line[0] * (denom / (fact(a) * fact(b)));
                for (i, &u) in falling[a].iter().enumerate() {
                    for (j, &v) in falling[b].iter().enumerate().skip(i) {
                        *coeff.entry((i, j)).or_insert(0i128) += c * u * v;
                    }
                }
                for j in 0..d - a - b {
                    line[j] = line[j + 1] - line[j];
                }
            }
            for x in 0..d - a {
                for y in 0..d - a - x {
                    grid[x][y] = grid[x + 1][y] - grid[x][y];
                }
            }
        }
        let mut terms = Terms::new();
        for ((i, j), c) in coeff {
            let div = if i == j { 2 * denom } else { denom };
            if c % div != 0 {
                return Ok(None);
            }
            if c != 0 {
                terms.insert(
                    (i, j),
                    i64::try_from(c / div).map_err(|_| "coefficient overflow")?,
                );
            }
        }
        Ok(Some(Conjecture { terms }))
    }
}

impl Conjecture {
    pub fn formula(&self) -> String {
        if self.terms.is_empty() {
            return "0".into();
        }
        self.terms
            .iter()
            .map(|(&(i, j), c)| format!("{c}·S{i}·S{j}"))
            .collect::<Vec<_>>()
            .join(" + ")
    }
    /// Mathematical prediction only. No source arithmetic guarantees.
    pub fn predict(&self, xs: &[i64]) -> Option<i128> {
        let sum = |k: usize| {
            xs.iter().try_fold(0i128, |s, &x| {
                s.checked_add((x as i128).checked_pow(k as u32)?)
            })
        };
        self.terms.iter().try_fold(0i128, |s, (&(i, j), &c)| {
            s.checked_add((c as i128).checked_mul(sum(i)?)?.checked_mul(sum(j)?)?)
        })
    }
    pub fn matches(&self, p: &Program) -> bool {
        p.plan()
            .is_some_and(|q| matches!(q.fields.as_slice(),[f] if f.axes==2 && f.terms==self.terms))
    }
}

const PROBES: &[&[i64]] = &[&[-2, 3], &[1, -3, 2], &[0, 1], &[-1], &[2, 2, -1, 0], &[]];

impl LawBook {
    /// Each distinct input consumes one observation. The oracle can be
    /// an independent implementation or a behavioral specification.
    pub fn discover(
        &self,
        budget: usize,
        read: impl FnMut(&[i64]) -> Result<i64, String>,
    ) -> Result<LawSearch, String> {
        let mut obs = Observations {
            read,
            cache: BTreeMap::new(),
            budget,
        };
        let mut report = LawSearch {
            observations: 0,
            conjecture: None,
            transferred: false,
            rejected: 0,
            witness: None,
        };
        let check = |law: &Conjecture,
                     obs: &mut Observations<_>,
                     report: &mut LawSearch|
         -> Result<bool, String> {
            for &xs in PROBES {
                let v = obs.get(xs)?;
                let guess = law.predict(xs).ok_or("prediction overflow")?;
                if v != guess {
                    report.witness = Some((xs.to_vec(), v as i64, guess));
                    report.rejected += 1;
                    return Ok(false);
                }
            }
            Ok(true)
        };
        for d in 0..=DEGREE {
            // Preflight the new diagonal so a budget miss is distinct
            // from an error raised by the user's oracle.
            let needed = (0..=d / 2)
                .filter(|&i| !obs.cache.contains_key(&[i as i64, (d - i) as i64][..]))
                .count()
                + usize::from(!obs.cache.contains_key(&[d as i64][..]));
            if obs.cache.len() + needed > budget {
                break;
            }
            let Some(law) = obs.interpolate(d)? else {
                continue;
            };
            if obs.cache.len()
                + PROBES
                    .iter()
                    .filter(|&&x| !obs.cache.contains_key(x))
                    .count()
                > budget
            {
                break;
            }
            if check(&law, &mut obs, &mut report)? {
                report.conjecture = Some(law);
                break;
            }
        }
        report.observations = obs.cache.len();
        Ok(report)
    }
}

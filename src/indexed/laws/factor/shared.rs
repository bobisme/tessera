use super::*;

#[test]
fn adaptive_validation_breaks_a_deliberate_three_input_collision() {
    // 60 S0 S6 - 232 S1 S5 - 171 S2 S4 + 283 S3² vanishes on
    // [0,1] and both fixed validation arrays. The middle coefficient
    // doubles when converting the difference to a symmetric kernel.
    let a = Factor(vec![1, 0, 0, 0, 0, 0, 1]);
    let b = Factor(vec![61, -232, -171, 566, -171, -232, 61]);
    let index = FactorIndex::shared(&[&b, &a], 6).unwrap();
    let oracle = |xs: &[i64]| Ok(xs.len() as i64 * xs.iter().map(|x| x.pow(6)).sum::<i64>());
    let fixed = index.fixed(3, oracle).unwrap();
    assert_eq!(fixed.observations, 3);
    assert!(fixed.fit.is_none());
    let mut trace = vec![];
    let active = index
        .adaptive(3, |xs| {
            trace.push(xs.to_owned());
            oracle(xs)
        })
        .unwrap();
    assert_eq!(trace.len(), 3);
    assert_eq!(trace[0], [0, 1]);
    assert!(!CHECKS[..2].contains(&trace[1].as_slice()));
    assert_eq!(active.fit.unwrap().factor(), &a);
    assert_eq!(index.fixed(4, oracle).unwrap().fit.unwrap().factor(), &a);
}
const CHECKS: &[&[i64]] = &[
    &[1, -3, 2],
    &[2, 2, -1, 0],
    &[0, 1, 3],
    &[-2, 1, 1],
    &[3, -3, 1],
    &[-3, -2, 2, 3],
];

impl<'a> FactorIndex<'a> {
    /// Prepare nested interpolation grids. Every additional input must
    /// increase rank for every unfinished system. Greedy failure does not
    /// imply that no common grid exists.
    pub fn shared(factors: &[&'a Factor], degree: usize) -> Result<Self, String> {
        if degree > DEGREE || factors.iter().any(|f| f.0.len() - 1 > degree) {
            return Err("invalid total degree".into());
        }
        let mut builders = factors
            .iter()
            .map(|f| Builder::new(f, degree))
            .collect::<Vec<_>>();
        'grid: for xs in grid() {
            let mut additions = vec![];
            for (i, b) in builders.iter().enumerate() {
                if b.full() {
                    continue;
                }
                let Some((k, row)) = b.reduce(&xs)? else {
                    continue 'grid;
                };
                additions.push((i, k, row));
            }
            for (i, k, row) in additions {
                builders[i].rows[k] = Some(row);
                builders[i].queries.push(xs.clone());
            }
            if builders.iter().all(Builder::full) {
                break;
            }
        }
        if builders.iter().any(|b| !b.full()) {
            return Err("incomplete shared interpolation grid".into());
        }
        let systems = builders
            .into_iter()
            .map(|b| (b.factor, Ok(b.finish())))
            .collect();
        Ok(Self { degree, systems })
    }

    /// Compare distinct fits at each interpolation size. Choose validation
    /// inputs by predicted disagreement; refuse unresolved ambiguity.
    pub fn adaptive(
        &self,
        budget: usize,
        read: impl FnMut(&[i64]) -> Result<i64, String>,
    ) -> Result<FactorSearch, String> {
        self.compare(budget, read, true)
    }
    /// Same candidate sets and stopping rule, fixed validation order.
    pub fn fixed(
        &self,
        budget: usize,
        read: impl FnMut(&[i64]) -> Result<i64, String>,
    ) -> Result<FactorSearch, String> {
        self.compare(budget, read, false)
    }
    fn compare(
        &self,
        budget: usize,
        read: impl FnMut(&[i64]) -> Result<i64, String>,
        adaptive: bool,
    ) -> Result<FactorSearch, String> {
        let mut obs = Observations {
            read,
            budget,
            cache: BTreeMap::new(),
        };
        let mut fit = None;
        let mut checks = 0;
        for size in 1..=36 {
            if size + 2 > budget {
                break;
            }
            let mut laws: Vec<FactorFit> = vec![];
            for (factor, system) in &self.systems {
                if factor.required(self.degree) != size + 2 {
                    continue;
                }
                let Some(system) = system.as_ref().map_err(Clone::clone)? else {
                    continue;
                };
                if let Some(f) = factor.interpolate(system, &mut obs)?
                    && !laws.iter().any(|l| l.law == f.law)
                {
                    laws.push(f);
                }
            }
            laws.retain(|f| {
                obs.cache
                    .iter()
                    .all(|(xs, &v)| f.law.predict(xs) == Some(v.into()))
            });
            while !laws.is_empty() && (checks < 2 || laws.len() > 1) && obs.cache.len() < budget {
                let mut unused = CHECKS
                    .iter()
                    .copied()
                    .filter(|&x| !obs.cache.contains_key(x));
                let next = if adaptive && laws.len() > 1 {
                    unused.min_by_key(|&x| {
                        let mut counts = BTreeMap::new();
                        for f in &laws {
                            *counts.entry(f.law.predict(x)).or_insert(0usize) += 1;
                        }
                        counts.values().map(|n| n * n).sum::<usize>()
                    })
                } else {
                    unused.next()
                };
                let Some(x) = next else {
                    break;
                };
                let v = obs.get(x)?;
                checks += 1;
                laws.retain(|f| f.law.predict(x) == Some(v));
            }
            if !laws.is_empty() {
                if checks >= 2 && laws.len() == 1 {
                    fit = laws.pop();
                }
                break;
            }
        }
        Ok(FactorSearch {
            observations: obs.cache.len(),
            fit,
        })
    }
}

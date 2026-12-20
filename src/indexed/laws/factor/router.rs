//! Learn which factors to attempt first. Only the divisibility test
//! excludes candidates; training never removes a family.
use super::*;

pub struct FactorRouter<'a, 'b> {
    index: &'a FactorIndex<'b>,
    hits: Vec<usize>,
    order: Vec<usize>,
    diagonal: Vec<i128>,
    seen: std::collections::BTreeSet<Terms>,
}

impl<'b> FactorIndex<'b> {
    /// Untrained control: preserve the library order among non-unit
    /// factors, keeping the general solver last.
    pub fn router(&self) -> FactorRouter<'_, 'b> {
        let mut order = (0..self.systems.len()).collect::<Vec<_>>();
        order.sort_by_key(|&i| self.systems[i].0.0.len() == 1);
        FactorRouter {
            index: self,
            hits: vec![0; order.len()],
            order,
            diagonal: self
                .systems
                .iter()
                .map(|(f, _)| f.0.iter().map(|&c| i128::from(c)).sum())
                .collect(),
            seen: Default::default(),
        }
    }
}

impl FactorRouter<'_, '_> {
    /// Count distinct successful source matches, using the original order
    /// for attribution even after earlier examples changed the ranking.
    pub fn learn(&mut self, p: &Program) -> Result<bool, String> {
        let result = self.index.discover(usize::MAX, |xs| {
            p.reference(xs)
                .and_then(|v| v.first().copied().ok_or("missing output".into()))
        })?;
        let Some(fit) = result.fit else {
            return Ok(false);
        };
        if !fit.law.matches(p) {
            return Err("training fit differs from source".into());
        }
        if !self.seen.insert(fit.law.terms) {
            return Ok(false);
        }
        let i = self
            .index
            .systems
            .iter()
            .position(|(f, _)| **f == fit.factor)
            .unwrap();
        self.hits[i] += 1;
        self.order.sort_by_key(|&i| {
            (
                self.index.systems[i].0.0.len() == 1,
                std::cmp::Reverse(self.hits[i]),
                i,
            )
        });
        Ok(true)
    }

    pub fn ranking(&self) -> impl Iterator<Item = (&Factor, usize)> {
        self.order
            .iter()
            .map(|&i| (self.index.systems[i].0, self.hits[i]))
    }

    /// On [1], twice the score must equal F(1,1) Q(1,1) with integral
    /// Q. A zero factor therefore requires a zero observation. This new
    /// question is charged to the budget and reused in all later fits.
    pub fn discover(
        &self,
        budget: usize,
        read: impl FnMut(&[i64]) -> Result<i64, String>,
    ) -> Result<FactorSearch, String> {
        self.search(budget, read, true)
    }

    /// Use the learned order without introducing a singleton question.
    pub fn ranked(
        &self,
        budget: usize,
        read: impl FnMut(&[i64]) -> Result<i64, String>,
    ) -> Result<FactorSearch, String> {
        self.search(budget, read, false)
    }

    fn search(
        &self,
        budget: usize,
        read: impl FnMut(&[i64]) -> Result<i64, String>,
        screen: bool,
    ) -> Result<FactorSearch, String> {
        let mut obs = Observations {
            read,
            budget,
            cache: BTreeMap::new(),
        };
        let mut fit = None;
        let mut opening = None;
        for &i in &self.order {
            let (factor, system) = &self.index.systems[i];
            if budget < factor.required(self.index.degree) {
                continue;
            }
            let Some(system) = system.as_ref().map_err(Clone::clone)? else {
                continue;
            };
            let d = self.diagonal[i];
            // With a tight budget, let the current family fit first if
            // the extra question would crowd out its validation probes.
            if screen
                && opening.is_none()
                && d.abs() != 1
                && (budget > factor.required(self.index.degree)
                    || system.queries.iter().any(|x| x == &[1]))
                && (obs.cache.len() < budget || obs.cache.contains_key(&[1][..]))
            {
                opening = Some(2 * obs.get(&[1])?);
            }
            if let Some(y) = opening {
                let compatible = if d == 0 { y == 0 } else { y % d == 0 };
                if !compatible {
                    continue;
                }
            }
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

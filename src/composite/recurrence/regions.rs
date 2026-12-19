use super::*;

impl Plans {
    fn rolling_cost(&self, n: usize) -> u128 {
        let mut len = n;
        let mut cost = n as u128;
        for &stage in &self.stages {
            let (loss, work) = match stage {
                Window(w) => (w - 1, 3),
                Lag(d) => (d, 2),
                _ => unreachable!(),
            };
            cost += len.min(loss) as u128;
            len = len.saturating_sub(loss);
            cost += len as u128 * work;
        }
        cost
    }

    pub(super) fn chosen_sparse(&self, n: usize) -> Option<&Candidate> {
        self.sparse(n)
            .filter(|c| c.cost(n, n.saturating_sub(self.shrink)) < self.rolling_cost(n))
    }
    pub(super) fn cost(&self, n: usize) -> u128 {
        let sparse = self.chosen_sparse(n).map_or_else(
            || self.rolling_cost(n),
            |c| c.cost(n, n.saturating_sub(self.shrink)),
        );
        sparse.min(self.direct_cost(n))
    }
    pub(in crate::composite) fn choice(&self, n: usize) -> String {
        if self.cost(n) >= self.direct_cost(n) {
            return "direct".into();
        }
        self.chosen_sparse(n).map_or_else(
            || "rolling".into(),
            |c| format!("d{}:{}", c.order, c.taps.len()),
        )
    }

    // Overwrite a position only after reading its last use. Subtract
    // first: even the transient sum is a subset of a source window.
    pub(super) fn roll(&self, v: &mut Vec<i64>) {
        for &stage in &self.stages {
            match stage {
                Window(1) => {}
                Window(w) => {
                    if w > v.len() {
                        v.clear();
                        return;
                    }
                    let mut sum = v[..w].iter().sum::<i64>();
                    let last = v.len() - w;
                    for i in 0..last {
                        let old = v[i];
                        v[i] = sum;
                        sum = sum - old + v[i + w];
                    }
                    v[last] = sum;
                    v.truncate(last + 1);
                }
                Lag(k) => {
                    let n = v.len().saturating_sub(k);
                    for i in 0..n {
                        v[i] = v[i + k] - v[i];
                    }
                    v.truncate(n);
                }
                _ => unreachable!(),
            }
        }
    }
}

enum Region {
    Linear(Plans),
    Abs,
    Sign,
}
pub(in crate::composite) struct Regions(Vec<Region>);
impl Regions {
    pub fn export(&self, index: usize, out: &mut String) -> Result<(), String> {
        for (i, r) in self.0.iter().enumerate() {
            if let Region::Linear(p) = r {
                p.export(format_args!("{index}_region{i}"), out)?;
            }
        }
        Ok(())
    }
    pub fn derive(g: &Graph) -> Option<Self> {
        let [(_, slot)] = g.outputs.as_slice() else {
            return None;
        };
        if *slot != g.nodes.len() || *slot > 32 {
            return None;
        }
        let mut regions = vec![];
        let mut chain = vec![];
        let mut window = false;
        for (i, node) in g.nodes.iter().enumerate() {
            if node.source != i {
                return None;
            }
            match node.op {
                Op::Stage(s @ (Window(_) | Lag(_))) => {
                    window |= matches!(s, Window(_));
                    chain.push(s);
                }
                Op::Abs | Op::Sign => {
                    if !chain.is_empty() {
                        regions.push(Region::Linear(Plans::linear(std::mem::take(&mut chain))?));
                    }
                    regions.push(if node.op == Op::Abs {
                        Region::Abs
                    } else {
                        Region::Sign
                    });
                }
                _ => return None,
            }
        }
        if !window || regions.is_empty() {
            return None;
        }
        if !chain.is_empty() {
            regions.push(Region::Linear(Plans::linear(chain)?));
        }
        Some(Self(regions))
    }
    pub fn run(&self, xs: &[i64]) -> Option<Vec<i64>> {
        let mut v = xs.to_vec();
        let mut bound = None;
        for r in &self.0 {
            match r {
                Region::Linear(p) => v = p.apply(v, &mut bound)?,
                Region::Abs if bound.is_some() => {
                    for x in &mut v {
                        *x = x.abs();
                    }
                }
                Region::Abs => {
                    for x in &mut v {
                        *x = x.checked_abs()?;
                    }
                }
                Region::Sign => {
                    bound = Some(1);
                    for x in &mut v {
                        *x = x.signum();
                    }
                }
            }
        }
        Some(v)
    }
    pub fn choice(&self, mut n: usize) -> String {
        self.0
            .iter()
            .map(|r| match r {
                Region::Abs => "abs".into(),
                Region::Sign => "sign".into(),
                Region::Linear(p) => {
                    let choice = p.chosen_sparse(n).map_or_else(
                        || "rolling".into(),
                        |c| format!("d{}:{}", c.order, c.taps.len()),
                    );
                    n = n.saturating_sub(p.shrink);
                    choice
                }
            })
            .collect::<Vec<_>>()
            .join("/")
    }
}

//! Offline measurements affect scheduling only. No input evidence is persisted.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowStrategy {
    Powers,
    Histogram,
    Lookup,
}

impl WindowStrategy {
    /// Column order for training observations and predictions.
    pub const ALL: [Self; 3] = [Self::Powers, Self::Histogram, Self::Lookup];
}

// power, term count, sampled cardinality, spacing, length, width
type Features = [u64; 6];
type Sample = (Features, [u64; 3]);

#[derive(Default)]
pub struct WindowCosts {
    samples: Vec<Sample>,
    first_win: Option<u64>,
}

fn features(p: &Plan<'_>, xs: &[i64], width: usize) -> Option<Features> {
    if p.fields.len() != 1 || p.fields[0].axes != 2 || width == 0 || width > xs.len() {
        return None;
    }
    // The prefix is only a cost hint. The selected implementation must
    // independently inspect all readings, even after an exact training hit.
    let mut a = [0i64; 32];
    let mut n = 0;
    for &x in xs.iter().take(64) {
        if !a[..n].contains(&x) {
            if n == a.len() {
                return None;
            }
            a[n] = x;
            n += 1;
        }
    }
    a[..n].sort_unstable();
    let d = if n > 1 { a[1].abs_diff(a[0]) } else { 1 };
    let spacing = if a[..n].windows(2).any(|v| v[1].abs_diff(v[0]) != d) {
        2
    } else {
        u64::from(d != 1)
    };
    Some([
        p.max_power as u64,
        p.fields[0].terms.len() as u64,
        n as u64,
        spacing,
        xs.len() as u64,
        width as u64,
    ])
}

impl WindowCosts {
    fn refresh(&mut self) {
        self.first_win = self
            .samples
            .iter()
            .filter(|(_, ns)| Self::choose(*ns) != WindowStrategy::Powers)
            .map(|(k, _)| k[4])
            .min();
    }
    /// Record median end-to-end nanoseconds for each strategy in ALL order.
    pub fn observe(
        &mut self,
        p: &Program,
        xs: &[i64],
        width: usize,
        ns: [u64; 3],
    ) -> Result<(), String> {
        let key = p
            .plan()
            .and_then(|q| features(&q, xs, width))
            .ok_or("unsupported training case")?;
        if ns.contains(&0) {
            return Err("expected positive times".into());
        }
        if let Some(row) = self.samples.iter_mut().find(|r| r.0 == key) {
            row.1 = ns;
        } else if self.samples.len() < 4096 {
            self.samples.push((key, ns));
        } else {
            return Err("cost library full".into());
        }
        self.refresh();
        Ok(())
    }
    pub fn save(&self) -> String {
        serde_json::to_string(&(1, &self.samples)).unwrap()
    }
    pub fn load(text: &str) -> Result<Self, String> {
        if text.len() > 1_048_576 {
            return Err("cost library too large".into());
        }
        let (version, rows): (u32, Vec<Sample>) =
            serde_json::from_str(text).map_err(|e| e.to_string())?;
        if version != 1
            || rows.len() > 4096
            || rows
                .iter()
                .any(|(k, v)| k[4] == 0 || k[5] == 0 || v.contains(&0))
        {
            return Err("invalid window cost library".into());
        }
        let mut model = Self {
            samples: rows,
            first_win: None,
        };
        model.refresh();
        Ok(model)
    }
    // Nearest observed workload with matching sampled alphabet shape.
    // Compare relative sizes; use u128 so even corrupt hints cannot overflow.
    fn estimate(&self, k: Features) -> Option<[u64; 3]> {
        let relative = |a: u64, b: u64| 100 * a.abs_diff(b) as u128 / a.max(b).max(1) as u128;
        let (key, ns) = self
            .samples
            .iter()
            .filter(|(x, _)| x[2..4] == k[2..4])
            .min_by_key(|(x, _)| {
                relative(x[0], k[0])
                    + relative(x[1], k[1])
                    + 3 * relative(x[4], k[4])
                    + relative(x[5], k[5])
            })?;
        Some(ns.map(|t| {
            ((t as u128 * k[4] as u128 / key[4] as u128).clamp(1, u64::MAX as u128)) as u64
        }))
    }
    pub fn predict(&self, p: &Program, xs: &[i64], width: usize) -> Option<[u64; 3]> {
        self.estimate(features(&p.plan()?, xs, width)?)
    }
    pub fn choose(ns: [u64; 3]) -> WindowStrategy {
        // Require a predicted 10% saving to pay for dispatch and noise.
        let best = if ns[1] <= ns[2] { 1 } else { 2 };
        if 10 * ns[best] as u128 <= 9 * ns[0] as u128 {
            WindowStrategy::ALL[best]
        } else {
            WindowStrategy::Powers
        }
    }
    /// Actual dispatch decision, including the cheap length check. `predict`
    /// can still be used to inspect all estimates below this threshold.
    pub fn select(&self, q: &Plan<'_>, xs: &[i64], width: usize) -> WindowStrategy {
        if self.first_win.is_none_or(|n| (xs.len() as u64) < n / 2) {
            return WindowStrategy::Powers;
        }
        features(q, xs, width)
            .and_then(|k| self.estimate(k))
            .map_or(WindowStrategy::Powers, Self::choose)
    }
    pub fn windows(&self, p: &Program, xs: &[i64], width: usize) -> Result<Vec<i64>, String> {
        let Some(q) = p.plan() else {
            return p.windows(xs, width);
        };
        let strategy = self.select(&q, xs, width);
        q.try_strategy(xs, width, strategy)
    }
}

impl Program {
    /// Time an entire candidate policy, including discovery and fallback.
    pub fn strategy_windows(
        &self,
        xs: &[i64],
        width: usize,
        strategy: WindowStrategy,
    ) -> Result<Vec<i64>, String> {
        match self.plan() {
            Some(q) => q.try_strategy(xs, width, strategy),
            None => self.windows(xs, width),
        }
    }
}

impl Plan<'_> {
    fn try_strategy(
        &self,
        xs: &[i64],
        width: usize,
        strategy: WindowStrategy,
    ) -> Result<Vec<i64>, String> {
        if width == 0 || width > xs.len() || self.fields.len() != 1 || self.fields[0].axes != 2 {
            return self.program.windows(xs, width);
        }
        if strategy != WindowStrategy::Powers {
            let lookup = strategy == WindowStrategy::Lookup;
            let fuel = if lookup { xs.len().min(2_000_000) } else { 0 };
            if let Some(plan) = self.program.observed_windows(xs, width, fuel)
                && (!lookup || plan.table.is_some())
            {
                return plan.run(if lookup { Lookup } else { Histogram }, xs);
            }
        }
        match self.power_windows(xs, width) {
            Some(values) => Ok(values),
            None => self.program.windows(xs, width),
        }
    }
}

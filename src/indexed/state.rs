//! Search for a smaller set of additive statistics for a rolling pair sum.
//! Coordinate zero is the fixed width and never needs an update.
use super::*;
use plan::Terms;
use std::collections::{BTreeMap, BTreeSet};

type Feature = BTreeMap<usize, i64>;
#[derive(Clone)]
struct Basis {
    features: BTreeMap<usize, Feature>,
    readout: Terms,
}

fn accumulate<K: Ord>(p: &mut BTreeMap<K, i64>, k: K, c: i64) -> Option<()> {
    let x = p.entry(k).or_default();
    *x = x.checked_add(c)?;
    Some(())
}

impl Basis {
    // If the original readout is a matching (loops allowed), every
    // partial derivative is a different nonzero multiple of a coordinate.
    // Thus no nonzero direction in the changing sums leaves it invariant.
    // Fewer linear features would have a nontrivial kernel. Every active
    // coordinate must occur at least once, and every feature already has
    // one monomial. This attains all three parts of our cost lower bound.
    fn minimal_original(&self) -> bool {
        let mut seen = BTreeSet::new();
        self.readout
            .keys()
            .all(|&(i, j)| seen.insert(i) && (i == j || seen.insert(j)))
            && self.readout.len() == seen.len().div_ceil(2)
    }
    fn original(terms: &Terms) -> Self {
        let active = terms.keys().flat_map(|&(i, j)| [i, j]).filter(|&k| k != 0);
        Self {
            features: active.map(|i| (i, Feature::from([(i, 1)]))).collect(),
            readout: terms.clone(),
        }
    }
    // Introduce U = A + c B. Substitute A = U - c B throughout the
    // quadratic readout; collect commuting products before dropping lanes.
    fn change(&self, a: usize, b: usize, c: i64) -> Option<Self> {
        let mut features = self.features.clone();
        for (&k, &v) in &self.features[&b] {
            accumulate(features.get_mut(&a)?, k, c.checked_mul(v)?)?;
        }
        features.get_mut(&a)?.retain(|_, x| *x != 0);
        let mut readout = Terms::new();
        let replace = |k| [(k, 1), (b, if k == a { -c } else { 0 })];
        for (&(i, j), &v) in &self.readout {
            for (r, x) in replace(i) {
                for (s, y) in replace(j) {
                    if x != 0 && y != 0 {
                        accumulate(
                            &mut readout,
                            (r.min(s), r.max(s)),
                            v.checked_mul(x)?.checked_mul(y)?,
                        )?;
                    }
                }
            }
        }
        readout.retain(|_, v| *v != 0);
        let used: BTreeSet<_> = readout.keys().flat_map(|&(i, j)| [i, j]).collect();
        features.retain(|i, _| used.contains(i));
        Some(Self { features, readout })
    }
    fn cost(&self) -> usize {
        3 * self.features.len()
            + self.features.values().map(Feature::len).sum::<usize>()
            + 2 * self.readout.len()
    }
    // Check the complete polynomial, independently of the inverse substitutions.
    fn agrees(&self, original: &Terms) -> bool {
        let unit = Feature::from([(0, 1)]);
        let f = |k| self.features.get(&k).unwrap_or(&unit);
        let mut p = Terms::new();
        for (&(i, j), &v) in &self.readout {
            for (&a, &x) in f(i) {
                for (&b, &y) in f(j) {
                    let Some(t) = v.checked_mul(x).and_then(|m| m.checked_mul(y)) else {
                        return false;
                    };
                    if accumulate(&mut p, (a.min(b), a.max(b)), t).is_none() {
                        return false;
                    }
                }
            }
        }
        p.retain(|_, v| *v != 0);
        p == *original
    }
}

pub struct WindowState<'a> {
    plan: Plan<'a>,
    basis: Basis,
    trials: usize,
    steps: Vec<(i32, i64, usize)>,
}

/// Scores describe estimated work saved by an accepted substitution.
/// Only relative positions and multipliers transfer, never source facts.
#[derive(Default, Clone)]
pub struct WindowRules(BTreeMap<(i32, i64), usize>);

impl WindowRules {
    pub fn save(&self) -> String {
        serde_json::to_string(
            &self
                .0
                .iter()
                .map(|(&(gap, c), &gain)| (gap, c, gain))
                .collect::<Vec<_>>(),
        )
        .unwrap()
    }
    pub fn load(text: &str) -> Result<Self, String> {
        if text.len() > 16384 {
            return Err("window library too large".into());
        }
        let entries: Vec<(i32, i64, usize)> =
            serde_json::from_str(text).map_err(|e| e.to_string())?;
        let mut rules = Self::default();
        for (gap, c, gain) in entries {
            if !(1..32).contains(&gap.unsigned_abs())
                || ![1, -1, 2, -2].contains(&c)
                || gain == 0
                || rules.0.insert((gap, c), gain).is_some()
            {
                return Err("invalid window rule".into());
            }
        }
        Ok(rules)
    }
    pub fn learn(&mut self, state: &WindowState<'_>) {
        for &(gap, c, saving) in &state.steps {
            let score = self.0.entry((gap, c)).or_default();
            *score = score.saturating_add(saving);
        }
    }
}

impl Program {
    /// One ordered pair sum. The budget counts attempted coordinate changes.
    pub fn discover_windows(&self, budget: usize) -> Option<WindowState<'_>> {
        self.search_windows(budget, &WindowRules::default())
    }
    pub fn search_windows(&self, budget: usize, rules: &WindowRules) -> Option<WindowState<'_>> {
        let plan = self.plan()?;
        let [field] = plan.fields.as_slice() else {
            return None;
        };
        if field.axes != 2 {
            return None;
        }
        let mut basis = Basis::original(&field.terms);
        let budget = if basis.minimal_original() {
            0
        } else {
            budget.min(4096)
        };
        let mut trials = 0;
        let mut steps = vec![];
        while trials < budget {
            let mut best = basis.clone();
            let mut choice = None;
            let mut candidates = vec![];
            for c in [1, -1, 2, -2] {
                for &a in basis.features.keys() {
                    for &b in basis.features.keys() {
                        if a == b {
                            continue;
                        }
                        let gap = b as i32 - a as i32;
                        let priority = rules.0.get(&(gap, c)).copied().unwrap_or_default();
                        candidates.push((priority, a, b, c, gap));
                    }
                }
            }
            candidates.sort_by_key(|x| std::cmp::Reverse(x.0));
            for (_, a, b, c, gap) in candidates.into_iter().take(budget - trials) {
                trials += 1;
                if let Some(next) = basis.change(a, b, c)
                    && next.cost() < best.cost()
                    && next.agrees(&field.terms)
                {
                    choice = Some((gap, c, basis.cost() - next.cost()));
                    best = next;
                }
            }
            let Some(step) = choice else { break };
            steps.push(step);
            basis = best;
        }
        Some(WindowState {
            plan,
            basis,
            trials,
            steps,
        })
    }
}

impl WindowState<'_> {
    /// Standalone guarded kernel. On None replay the original ordered
    /// windows. A common envelope covers source, updates and readout.
    pub fn rust(&self) -> String {
        let field = &self.plan.fields[0];
        let mut degree = field.degree;
        let mut scale = field.scale;
        let mut mass = [1u128; plan::MAX_DEGREE + 1];
        let mut powers = [0usize; plan::MAX_DEGREE + 1];
        let mut setup = String::new();
        let mut update = String::new();
        for (&k, f) in &self.basis.features {
            powers[k] = *f.keys().next_back().unwrap();
            mass[k] = f.values().map(|c| c.unsigned_abs() as u128).sum();
            scale = scale.max(mass[k]);
            degree = degree.max(powers[k]);
            write!(setup, "let mut s{k}=0i64; let f{k}=|x:i64| 0i64").unwrap();
            for (i, c) in f {
                write!(setup, "+({c}i64)*x.pow({i})").unwrap();
            }
            writeln!(setup, "; for &x in &xs[..width]{{s{k}+=f{k}(x);}}").unwrap();
            writeln!(update, "s{k}-=f{k}(xs[i-1]); s{k}+=f{k}(xs[i+width-1]);").unwrap();
        }
        let mut answer = String::from("0i64");
        let mut sum = 0u128;
        for (&(i, j), &c) in &self.basis.readout {
            degree = degree.max(powers[i] + powers[j]);
            sum = sum.saturating_add(
                (c.unsigned_abs() as u128)
                    .saturating_mul(mass[i])
                    .saturating_mul(mass[j]),
            );
            write!(answer, "+({c}i64)*s{i}*s{j}").unwrap();
        }
        scale = scale.max(sum);
        format!(
            r#"pub fn sliding(xs:&[i64],width:usize)->Option<Vec<i64>>{{
    if width==0{{return None;}}
    if width>xs.len(){{return Some(vec![]);}}
    let m=xs.iter().map(|x|x.unsigned_abs()).max().unwrap_or(1).max(1) as u128;
    if {scale}u128.saturating_mul(m.saturating_pow({degree})).saturating_mul((width as u128).saturating_pow(2))>i64::MAX as u128{{return None;}}
    let s0=width as i64; let _=s0;
    {setup}
    let mut out=Vec::with_capacity(xs.len()-width+1);
    for i in 0..=xs.len()-width{{
        if i>0{{{update}}}
        out.push({answer});
    }}
    Some(out)
}}
"#
        )
    }
    pub fn lean(&self) -> Result<String, String> {
        let coordinate = |k| {
            if k == 0 {
                return "(total xs (fun _ => 1))".to_owned();
            }
            let terms = self.basis.features[&k]
                .iter()
                .map(|(i, c)| format!("({c}) * (x ^ {i})"))
                .collect::<Vec<_>>();
            format!("(total xs (fun x => {}))", terms.join(" + "))
        };
        let mut expr = String::from("0");
        for (&(i, j), &c) in &self.basis.readout {
            write!(expr, " + ({c}) * {} * {}", coordinate(i), coordinate(j)).unwrap();
            if expr.len() > 16384 {
                return Err("sliding proof term too large".into());
            }
        }
        self.plan.lean_with_state(Some((
            &expr,
            self.basis.features.values().any(|f| f.len() > 1),
        )))
    }
    pub fn lanes(&self) -> usize {
        self.basis.features.len()
    }
    pub fn trials(&self) -> usize {
        self.trials
    }
    pub fn cost(&self) -> usize {
        self.basis.cost()
    }
    pub fn substitutions(&self) -> &[(i32, i64, usize)] {
        &self.steps
    }
    pub fn explain(&self) -> String {
        let mut s = format!(
            "{} rolling sums, {} trials, cost {}\nS0 = width\n",
            self.lanes(),
            self.trials,
            self.cost()
        );
        for (k, f) in &self.basis.features {
            let expr = f
                .iter()
                .map(|(i, c)| format!("{c}*x^{i}"))
                .collect::<Vec<_>>()
                .join(" + ");
            writeln!(s, "S{k} = sum({expr})").unwrap();
        }
        if self.basis.readout.is_empty() {
            return s + "0";
        }
        s + self
            .basis
            .readout
            .iter()
            .map(|((i, j), c)| format!("{c}*S{i}*S{j}"))
            .collect::<Vec<_>>()
            .join(" + ")
            .as_str()
    }
    // Prove sufficient bounds for every original partial result and
    // every transformed operation. Removal happens before insertion.
    pub(super) fn safe(&self, width: usize, m: u128) -> bool {
        if !self.plan.safe(width, m) {
            return false;
        }
        let mut bounds = [0u128; plan::MAX_DEGREE + 1];
        bounds[0] = width as u128;
        for (&k, f) in &self.basis.features {
            let mut b = 0u128;
            for (&i, &c) in f {
                b = b.saturating_add(
                    (c.unsigned_abs() as u128).saturating_mul(m.saturating_pow(i as u32)),
                );
            }
            bounds[k] = b.saturating_mul(width as u128);
            if bounds[k] > i64::MAX as u128 {
                return false;
            }
        }
        self.basis.readout.iter().fold(0u128, |s, (&(i, j), &c)| {
            s.saturating_add(
                (c.unsigned_abs() as u128)
                    .saturating_mul(bounds[i])
                    .saturating_mul(bounds[j]),
            )
        }) <= i64::MAX as u128
    }
    pub fn guarded(&self, xs: &[i64], width: usize) -> bool {
        width > 0 && width <= xs.len() && self.safe(width, plan::magnitude(xs))
    }
    pub fn windows(&self, xs: &[i64], width: usize) -> Result<Vec<i64>, String> {
        if width == 0 {
            return Err("window width must be positive".into());
        }
        if width > xs.len() {
            return Ok(vec![]);
        }
        if !self.guarded(xs, width) {
            return xs
                .windows(width)
                .enumerate()
                .map(|(i, w)| {
                    self.plan
                        .program
                        .reference(w)
                        .map(|v| v[0])
                        .map_err(|e| format!("window {i}: {e}"))
                })
                .collect();
        }
        let mut sums = [0i64; plan::MAX_DEGREE + 1];
        sums[0] = width as i64;
        let update = |s: &mut [i64], x: i64, sign: i64| {
            for (&k, f) in &self.basis.features {
                let value: i64 = f.iter().map(|(&i, &c)| c * x.pow(i as u32)).sum();
                s[k] += sign * value;
            }
        };
        for &x in &xs[..width] {
            update(&mut sums, x, 1);
        }
        let mut out = Vec::with_capacity(xs.len() - width + 1);
        for i in 0..=xs.len() - width {
            if i > 0 {
                update(&mut sums, xs[i - 1], -1);
                update(&mut sums, xs[i + width - 1], 1);
            }
            out.push(
                self.basis
                    .readout
                    .iter()
                    .map(|(&(i, j), &c)| c * sums[i] * sums[j])
                    .sum(),
            );
        }
        Ok(out)
    }
}

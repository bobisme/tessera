//! Find shared shifted subexpressions in a branching linear graph.
//! Search sees only the impulse response, never the operator names.
use super::*;
use stages::Stage::{Lag, Window};

const WIDTH: usize = 64;
type Recipe = Vec<(usize, i64)>;

/// An explicit, bounded collection of factor sequences. Coefficients,
/// dimensions, safety limits and proof results never cross programs.
#[derive(Default)]
pub struct CircuitLibrary {
    recipes: Vec<Recipe>,
}
impl CircuitLibrary {
    pub fn save(&self) -> String {
        serde_json::to_string(&self.recipes).unwrap()
    }
    pub fn load(text: &str) -> Result<Self, String> {
        if text.len() > 65536 {
            return Err("oversize circuit library".into());
        }
        let recipes: Vec<Recipe> = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if recipes.len() > 32
            || recipes.iter().any(|r| {
                r.is_empty()
                    || r.len() >= WIDTH
                    || r.iter()
                        .any(|&(d, s)| d == 0 || d >= WIDTH || s.unsigned_abs() != 1)
            })
        {
            return Err("invalid shift recipe".into());
        }
        Ok(Self { recipes })
    }
    fn offer(&mut self, c: &Circuit) {
        if c.factors.is_empty() || self.recipes.contains(&c.factors) {
            return;
        }
        if self.recipes.len() == 32 {
            self.recipes.remove(0);
        }
        self.recipes.push(c.factors.clone());
    }
}

#[derive(Clone, Debug)]
pub(super) struct Circuit {
    // Start with the dot product, then apply v[i] += sign*v[i+d].
    taps: Vec<(usize, i64)>,
    factors: Vec<(usize, i64)>,
    shrink: usize,
    limit: u64,
    reused: bool,
}

impl Circuit {
    fn flat(weights: &[i64]) -> Self {
        Self {
            taps: weights
                .iter()
                .copied()
                .enumerate()
                .filter(|&(_, c)| c != 0)
                .collect(),
            factors: vec![],
            shrink: weights.len() - 1,
            limit: 0,
            reused: false,
        }
    }
    fn cost(&self) -> usize {
        self.taps.len() + self.factors.len()
    }
    fn quotient(w: &[i64], d: usize, sign: i64) -> Option<Vec<i64>> {
        if d >= w.len() {
            return None;
        }
        let mut q = w.to_vec();
        for i in d..w.len() {
            q[i] -= sign * q[i - d];
        }
        if q[w.len() - d..].iter().any(|&x| x != 0) {
            return None;
        }
        q.truncate(w.len() - d);
        // The input is bounded by u32::MAX, so a quotient step (at
        // most WIDTH additions) cannot overflow i64.
        if q.iter().any(|x| x.unsigned_abs() > u32::MAX as u64) {
            return None;
        }
        Some(q)
    }
    fn transfer(w: &[i64], recipe: &Recipe) -> Option<Self> {
        let mut q = w.to_vec();
        for &(d, s) in recipe.iter().rev() {
            q = Self::quotient(&q, d, s)?;
        }
        let mut c = Self::flat(&q);
        c.factors = recipe.clone();
        c.shrink = w.len() - 1;
        c.reused = true;
        c.check(w)?;
        Some(c)
    }
    // Bounded search over exact quotients by 1 ± E^d. The leading 1
    // determines the quotient uniquely, including its zero padding.
    fn search(w: &[i64], budget: &mut usize) -> Self {
        let mut best = Self::flat(w);
        if best.cost() <= 2 {
            return best;
        }
        for d in (1..w.len()).rev() {
            for sign in [1i64, -1] {
                if *budget == 0 {
                    return best;
                }
                *budget -= 1;
                let Some(q) = Self::quotient(w, d, sign) else {
                    continue;
                };
                // Strictly shrink the support; bound intermediate growth.
                if q.iter().filter(|&&x| x != 0).count() >= w.iter().filter(|&&x| x != 0).count() {
                    continue;
                }
                let mut sub = Self::search(&q, budget);
                if sub.cost() + 1 < best.cost() {
                    sub.factors.push((d, sign));
                    sub.shrink += d;
                    best = sub;
                }
            }
        }
        best
    }

    // Independent forward expansion. Bound every intermediate, including
    // partial dot products, even when final coefficients cancel.
    fn check(&self, w: &[i64]) -> Option<u64> {
        if self.shrink + 1 != w.len() {
            return None;
        }
        let width = self.factors.iter().try_fold(w.len(), |n, &(d, s)| {
            (d > 0 && s.unsigned_abs() == 1 && d < n).then(|| n - d)
        })?;
        let mut v = vec![0i128; width];
        let mut mass = 0u64;
        for &(k, c) in &self.taps {
            *v.get_mut(k)? += c as i128;
            mass = mass.checked_add(c.unsigned_abs())?;
        }
        for &(d, s) in &self.factors {
            mass = mass.checked_mul(2)?;
            v.resize(v.len() + d, 0);
            for i in (d..v.len()).rev() {
                v[i] += s as i128 * v[i - d];
            }
        }
        v.iter()
            .copied()
            .eq(w.iter().map(|&x| x as i128))
            .then_some(mass)
    }

    pub fn derive(g: &Graph, library: &mut CircuitLibrary, mut trials: usize) -> Option<Self> {
        let [(_, slot)] = g.outputs.as_slice() else {
            return None;
        };
        if *slot != g.nodes.len()
            || *slot > 32
            || !g.nodes.iter().any(|n| matches!(n.op, Op::Binary(..)))
        {
            return None;
        }
        let mut shapes = vec![(0usize, 1u64)];
        let mut work = 0;
        for node in &g.nodes {
            let (len, m) = shapes[node.source];
            let (loss, scale, cost) = match node.op {
                Op::Stage(Window(w)) => {
                    (len.checked_add(w - 1)?, m.checked_mul(w as u64)?, w.min(4))
                }
                Op::Stage(Lag(k)) => (len.checked_add(k)?, m.checked_mul(2)?, 1),
                Op::Binary(Binary::Add | Binary::Sub, b) if shapes[b].0 == len => {
                    (len, m.checked_add(shapes[b].1)?, 1)
                }
                _ => return None,
            };
            if loss >= WIDTH || scale > u32::MAX as u64 {
                return None;
            }
            work += cost;
            shapes.push((loss, scale));
        }
        let shrink = shapes[*slot].0;
        let mut impulse = vec![0; 2 * shrink + 1];
        impulse[shrink] = 1;
        let Value::Vector(mut w) = g.execute(impulse, false).ok()?.pop()? else {
            return None;
        };
        w.reverse();
        let mut c = Self::flat(&w);
        for recipe in &library.recipes {
            if let Some(candidate) = Self::transfer(&w, recipe)
                && candidate.cost() < c.cost()
            {
                c = candidate;
            }
        }
        if !c.reused {
            c = Self::search(&w, &mut trials);
        }
        if c.cost() >= work {
            return None;
        }
        let scale = shapes.iter().map(|p| p.1).max()?.max(c.check(&w)?);
        c.limit = i64::MAX as u64 / scale;
        library.offer(&c);
        Some(c)
    }
    pub fn run(&self, xs: &[i64]) -> Option<Vec<i64>> {
        if xs.iter().any(|x| x.unsigned_abs() > self.limit) {
            return None;
        }
        let extra = self.factors.iter().map(|p| p.0).sum::<usize>();
        let mut v = vec![0; xs.len().saturating_sub(self.shrink - extra)];
        for &(k, c) in &self.taps {
            for (y, &x) in v.iter_mut().zip(xs.iter().skip(k)) {
                *y += c * x;
            }
        }
        for &(d, s) in &self.factors {
            let n = v.len().saturating_sub(d);
            for i in 0..n {
                v[i] += s * v[i + d];
            }
            v.truncate(n);
        }
        Some(v)
    }
    pub fn explain(&self) -> String {
        format!(
            "Shift circuit: taps {:?}; (offset, sign) factors {:?}{}; checked fallback above magnitude {}.\n",
            self.taps,
            self.factors,
            if self.reused {
                " (reused and rechecked)"
            } else {
                ""
            },
            self.limit
        )
    }
    pub fn native(&self, slot: usize, fmt: &str) -> String {
        // Inline small stages into the initial vectorized pass. Expanding
        // one factor doubles absolute mass, already covered by check().
        let mut taps = self.taps.clone();
        let mut remaining = self.factors.as_slice();
        while taps.len() <= 4
            && let Some((&(d, s), rest)) = remaining.split_first()
        {
            for i in 0..taps.len() {
                let (offset, c) = taps[i];
                taps.push((offset + d, c * s));
            }
            remaining = rest;
        }
        taps.sort_unstable();
        let width = self.shrink + 1 - remaining.iter().map(|p| p.0).sum::<usize>();
        let mut code = format!(
            "pub fn kernel(xs:&[i64])->Option<String>{{\n\
          if let Some(v{slot})=shift_values(xs){{return Some(format!({fmt:?}));}}\n\
          checked(xs)\n}}\n\
          fn shift_values(xs:&[i64])->Option<Vec<i64>>{{\n\
          if xs.iter().fold(false,|bad,x|bad | (x.unsigned_abs()>{}u64)){{return None;}}\n\
          let mut v:Vec<i64>=xs.windows({width}).map(|x|0i64",
            self.limit
        );
        for (k, c) in taps {
            write!(code, "+({c}i64)*x[{k}]").unwrap();
        }
        code.push_str(").collect();\n");
        for &(d, s) in remaining {
            let op = if s == 1 { "+" } else { "-" };
            writeln!(code,"let n=v.len().saturating_sub({d});\nfor i in 0..n{{v[i]=v[i]{op}v[i+{d}];}}\nv.truncate(n);").unwrap();
        }
        code.push_str("Some(v)\n}\n");
        code
    }
    pub fn export(&self, g: &Graph, id: usize, out: &mut String) {
        writeln!(out,"\nnamespace Recurrence.C{id}\nopen Streams\nset_option maxHeartbeats 4000000\nset_option maxRecDepth 4096\ndef k0 : Kernel := [1]").unwrap();
        for (i, node) in g.nodes.iter().enumerate() {
            let a = node.source;
            let expr = match node.op {
                Op::Stage(Window(w)) => format!("window k{a} {w}"),
                Op::Stage(Lag(d)) => format!("lag k{a} {d}"),
                Op::Binary(Binary::Add, b) => format!("add k{a} k{b}"),
                Op::Binary(Binary::Sub, b) => format!("add k{a} (k{b}.map (-·))"),
                _ => unreachable!(),
            };
            writeln!(out, "def k{} : Kernel := {expr}", i + 1).unwrap();
        }
        let mut base = vec![0; self.shrink + 1 - self.factors.iter().map(|p| p.0).sum::<usize>()];
        for &(k, c) in &self.taps {
            base[k] = c;
        }
        writeln!(out, "def r0 : Kernel := {base:?}").unwrap();
        for (i, &(d, s)) in self.factors.iter().enumerate() {
            let term = if s == 1 {
                format!("r{i}")
            } else {
                format!("(r{i}.map (-·))")
            };
            writeln!(out, "def r{} := add r{i} (shift {term} {d})", i + 1).unwrap();
        }
        let (a, b) = (self.factors.len(), g.nodes.len());
        writeln!(out,"theorem circuit (x : SeqI) : dot r{a} x = dot k{b} x := by\n  have h : r{a} = k{b} := by decide +kernel\n  rw [h]\nend Recurrence.C{id}").unwrap();
    }
}

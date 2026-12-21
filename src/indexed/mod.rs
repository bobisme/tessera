//! Experimental, integer-only reductions over one input. No selection certificates.
mod finite;
pub use finite::{DomainPlan, Representation, WindowCosts, WindowStrategy};
mod gaps;
pub use gaps::{InteractionLaw, InteractionPlan};
mod incremental;
pub use gaps::{
    GapLaw, GapProperties, GapRefinement, GapSearch, GapShape, GapSolutions, GapViolation,
};
mod laws;
pub use laws::{
    Conjecture, Experiment, ExperimentResult, Factor, FactorFamily, FactorFit, FactorIndex,
    FactorRouter, FactorSearch, LawBook, LawPairs, LawSearch, Probe,
};
pub(crate) mod parser;
pub(crate) mod plan;
mod prefixes;
pub use prefixes::{PairCost, PrefixLaw, PrefixSearch};
mod proof;
mod safety;
mod state;
pub use incremental::Live;
pub use plan::Plan;
pub use safety::{Accumulator, Decision, PrefixRule};
pub use state::{WindowRules, WindowState};
use std::fmt::Write;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Read(usize),
    Add(usize, usize),
    Sub(usize, usize),
    Mul(usize, usize),
}

#[derive(Clone, Debug, PartialEq)]
struct Reduction {
    axes: Vec<String>,
    nodes: Vec<Op>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    fields: Vec<(String, Reduction)>,
}

impl Program {
    // Only this exact indexed tree has a scalar report certificate.
    pub(crate) fn is_distance(&self) -> bool {
        matches!(self.fields.as_slice(), [(_,r)] if r.axes.len()==2 &&
            r.nodes == [Op::Read(0), Op::Read(1), Op::Sub(0,1), Op::Mul(2,2)])
    }

    pub(crate) fn combine<'a>(programs: impl Iterator<Item = &'a Program>) -> Self {
        Self {
            fields: programs.flat_map(|p| p.fields.iter().cloned()).collect(),
        }
    }
}

// Center on the first element. The running sum of squares is a prefix
// of a single row, so overflow there implies failure of the full sum.
pub(crate) fn distance(xs: &[i64]) -> Result<i64, String> {
    let Some(&origin) = xs.first() else {
        return Ok(0);
    };
    let mut sum = 0i128;
    let mut energy = 0i64;
    for &x in xs {
        let d = x
            .checked_sub(origin)
            .ok_or("distance difference overflow")?;
        energy = d
            .checked_mul(d)
            .and_then(|q| energy.checked_add(q))
            .ok_or("distance energy overflow")?;
        sum += i128::from(d);
    }
    // sum² ≤ n * energy by Cauchy-Schwarz. Both fit i128 for any
    // addressable i64 slice, including the final factor of two.
    let result = 2 * (xs.len() as i128 * i128::from(energy) - sum * sum);
    i64::try_from(result).map_err(|_| "distance overflow (i64)".into())
}

impl Reduction {
    fn direct(&self, xs: &[i64]) -> Result<i64, String> {
        let mut slots = vec![0i64; self.nodes.len()];
        let mut sum = 0i64;
        for (i, &x) in xs.iter().enumerate() {
            let inner = if self.axes.len() == 2 {
                xs
            } else {
                std::slice::from_ref(&x)
            };
            for (j, &y) in inner.iter().enumerate() {
                for (id, &op) in self.nodes.iter().enumerate() {
                    slots[id] = match op {
                        Op::Read(axis) => Some([x, y][axis]),
                        Op::Add(a, b) => slots[a].checked_add(slots[b]),
                        Op::Sub(a, b) => slots[a].checked_sub(slots[b]),
                        Op::Mul(a, b) => slots[a].checked_mul(slots[b]),
                    }
                    .ok_or_else(|| format!("integer overflow at %{id} (i={i}, j={j})"))?;
                }
                sum = sum
                    .checked_add(*slots.last().unwrap())
                    .ok_or_else(|| format!("sum overflow at (i={i}, j={j})"))?;
            }
        }
        Ok(sum)
    }
}

#[test]
#[ignore = "single-core distance timing trial"]
fn distance_trial() {
    use std::{hint::black_box, time::Instant};
    let p = Program::parse("f(xs) ← ∑i,j (xs[i] - xs[j])²").unwrap();
    for n in [256, 1024, 4096] {
        let xs = (0..n)
            .map(|i| i64::MAX - (i * 397 % 811))
            .collect::<Vec<_>>();
        let expected = p.reference(&xs).unwrap()[0];
        assert_eq!(distance(&xs).unwrap(), expected);
        let mut direct = vec![];
        let mut linear = vec![];
        for _ in 0..9 {
            let t = Instant::now();
            assert_eq!(p.reference(black_box(&xs)).unwrap()[0], expected);
            direct.push(t.elapsed());
            let t = Instant::now();
            for _ in 0..512 {
                assert_eq!(distance(black_box(&xs)).unwrap(), expected);
            }
            linear.push(t.elapsed() / 512);
        }
        direct.sort();
        linear.sort();
        println!("n={n} direct {:?}, centered {:?}", direct[4], linear[4]);
    }
}

impl Program {
    /// Emit the original evaluation order for an embedded one-field reduction.
    pub(crate) fn direct_rust(&self, src: usize) -> String {
        let r = &self.fields[0].1;
        let mut body = format!("{{let mut acc=0i64; for &x in v{src}.iter() {{\n");
        if r.axes.len() == 2 {
            writeln!(body, "for &y in v{src}.iter() {{").unwrap();
        }
        for (i, op) in r.nodes.iter().enumerate() {
            let value = match *op {
                Op::Read(k) => ["x", "y"][k].to_owned(),
                Op::Add(a, b) => format!("a{a}.checked_add(a{b})?"),
                Op::Sub(a, b) => format!("a{a}.checked_sub(a{b})?"),
                Op::Mul(a, b) => format!("a{a}.checked_mul(a{b})?"),
            };
            writeln!(body, "let a{i}={value};").unwrap();
        }
        writeln!(body, "acc=acc.checked_add(a{})?; }}", r.nodes.len() - 1).unwrap();
        if r.axes.len() == 2 {
            body.push('}');
        }
        body.push_str(" acc }");
        body
    }
    pub(crate) fn work(&self) -> (usize, usize) {
        let r = &self.fields[0].1;
        (r.axes.len(), r.nodes.len() + 1)
    }
    pub fn reference(&self, xs: &[i64]) -> Result<Vec<i64>, String> {
        self.fields
            .iter()
            .map(|(name, r)| r.direct(xs).map_err(|e| format!("{name}: {e}")))
            .collect()
    }
    pub fn inspect(&self) -> String {
        let mut out = String::new();
        for (name, r) in &self.fields {
            writeln!(out, "{name}: ∑{} over Int[n]", r.axes.join(",")).unwrap();
            for (id, &op) in r.nodes.iter().enumerate() {
                let expr = match op {
                    Op::Read(k) => format!("input[{}]", r.axes[k]),
                    Op::Add(a, b) => format!("Add %{a} %{b}"),
                    Op::Sub(a, b) => format!("Sub %{a} %{b}"),
                    Op::Mul(a, b) => format!("Mul %{a} %{b}"),
                };
                writeln!(out, "  %{id} = {expr} : Int").unwrap();
            }
            writeln!(out, "  Sum %{} : Int", r.nodes.len() - 1).unwrap();
        }
        out
    }
    pub fn render(&self, values: &[i64]) -> String {
        let fields = self
            .fields
            .iter()
            .zip(values)
            .map(|((name, _), x)| format!("{name}: {x}"))
            .collect::<Vec<_>>();
        format!("⟨{}⟩", fields.join(", "))
    }
}

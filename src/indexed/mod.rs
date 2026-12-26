//! Experimental, integer-only reductions over one input. No selection certificates.
mod distance;
pub(crate) use distance::distance;
pub(crate) mod exact;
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
mod rows;
mod safety;
mod state;
pub use incremental::Live;
pub use plan::Plan;
pub use safety::{Accumulator, Decision, PrefixRule};
pub use state::{WindowRules, WindowState};
use std::fmt::Write;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Op {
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

/// One reduction as its reference loops evaluate it.
pub(crate) struct Loops<'a> {
    pub(crate) name: &'a str,
    pub(crate) axes: usize,
    /// Each operation's result has its position as its number.
    pub(crate) operations: &'a [Op],
}

impl Program {
    /// The only field of an embedded reduction.
    pub(crate) fn reduction(&self) -> Loops<'_> {
        let (name, reduction) = &self.fields[0];
        Loops {
            name,
            axes: reduction.axes.len(),
            operations: &reduction.nodes,
        }
    }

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

#[cfg(test)]
thread_local! {
    /// How many rows were added term by term.
    static PAIR_ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Reduction {
    fn direct(&self, xs: &[i64]) -> Result<i64, String> {
        let mut slots = vec![0i64; self.nodes.len()];
        (0..xs.len()).try_fold(0i64, |sum, i| self.row(xs, i, sum, &mut slots))
    }

    /// Add the terms of one first index to `sum`, in order.
    fn row(&self, xs: &[i64], i: usize, mut sum: i64, slots: &mut [i64]) -> Result<i64, String> {
        #[cfg(test)]
        PAIR_ROWS.set(PAIR_ROWS.get() + 1);
        let x = xs[i];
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
        self.loops_rust(src, false)
    }

    /// The same loops, failing with the text `Reduction::direct` gives.
    pub(crate) fn located_rust(&self, src: usize) -> String {
        self.loops_rust(src, true)
    }

    fn loops_rust(&self, src: usize, located: bool) -> String {
        let r = &self.fields[0].1;
        let pairs = r.axes.len() == 2;
        let each = |x: &str, i: &str| {
            if located {
                format!("for ({i},&{x}) in v{src}.iter().enumerate() {{\n")
            } else {
                format!("for &{x} in v{src}.iter() {{\n")
            }
        };
        let fail = |what: String| {
            if located {
                let j = if pairs { "{j}" } else { "0" };
                format!(".ok_or_else(||format!(\"{what} (i={{i}}, j={j})\"))?")
            } else {
                "?".into()
            }
        };
        let mut body = format!("{{let mut acc=0i64; {}", each("x", "i"));
        if pairs {
            body.push_str(&each("y", "j"));
        }
        for (i, op) in r.nodes.iter().enumerate() {
            let overflow = || fail(format!("integer overflow at %{i}"));
            let value = match *op {
                Op::Read(k) => ["x", "y"][k].to_owned(),
                Op::Add(a, b) => format!("a{a}.checked_add(a{b}){}", overflow()),
                Op::Sub(a, b) => format!("a{a}.checked_sub(a{b}){}", overflow()),
                Op::Mul(a, b) => format!("a{a}.checked_mul(a{b}){}", overflow()),
            };
            writeln!(body, "let a{i}={value};").unwrap();
        }
        let last = r.nodes.len() - 1;
        let overflow = fail("sum overflow at".into());
        writeln!(body, "acc=acc.checked_add(a{last}){overflow}; }}").unwrap();
        if pairs {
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

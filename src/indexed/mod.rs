//! Experimental, integer-only reductions over one input. No selection certificates.
mod incremental;
mod parser;
mod plan;
mod proof;
pub use incremental::Live;
pub use plan::Plan;
use std::fmt::Write;

#[derive(Clone, Copy, Debug)]
enum Op {
    Read(usize),
    Add(usize, usize),
    Sub(usize, usize),
    Mul(usize, usize),
}

#[derive(Clone)]
struct Reduction {
    axes: Vec<String>,
    nodes: Vec<Op>,
}

pub struct Program {
    fields: Vec<(String, Reduction)>,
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

impl Program {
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

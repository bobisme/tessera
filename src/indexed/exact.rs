//! A reduction on Ints of any size. A sum over all pairs is a polynomial in the
//! sums of powers, so it takes one pass for each power and not one per pair.
use super::{Op, Program, Reduction};
use crate::integer::Integer;
use std::collections::BTreeMap;

/// Powers of the two items, with their coefficients.
type Terms = BTreeMap<(usize, usize), Integer>;

const MAX_POWER: usize = 1 << 10;
const MAX_TERMS: usize = 1 << 12;
/// Steps of the loops over pairs, for the few expressions without a short
/// polynomial. About ten seconds.
const MAX_STEPS: usize = 1 << 26;

const TOO_LONG: &str =
    "this sum over pairs needs Ints beyond 64 bits, and its formula is too long to do that quickly";

impl Program {
    /// The only field of an embedded reduction.
    pub(crate) fn exact(&self, xs: &[Integer]) -> Result<Integer, String> {
        let reduction = &self.fields[0].1;
        if reduction.axes.len() == 1 {
            return reduction.loops(xs);
        }
        match reduction.polynomial()? {
            Some(terms) => sum_of_powers(&terms, xs),
            None => {
                let steps = xs.len().saturating_mul(xs.len());
                if steps.saturating_mul(reduction.nodes.len()) > MAX_STEPS {
                    return Err(TOO_LONG.into());
                }
                reduction.loops(xs)
            }
        }
    }
}

/// Whether the message says that a sum would take too long.
pub(crate) fn is_too_long(message: &str) -> bool {
    message == TOO_LONG
}

fn sum_of_powers(terms: &Terms, xs: &[Integer]) -> Result<Integer, String> {
    let highest = terms.keys().map(|&(i, j)| i.max(j)).max().unwrap_or(0);
    let mut used = vec![false; highest + 1];
    for &(i, j) in terms.keys() {
        (used[i], used[j]) = (true, true);
    }
    let mut sums: Vec<Integer> = vec![0.into(); highest + 1];
    for x in xs {
        let mut power: Integer = 1.into();
        for (at, sum) in sums.iter_mut().enumerate() {
            if at > 0 {
                power = power.times(x)?;
            }
            if used[at] {
                *sum = sum.plus(&power)?;
            }
        }
    }
    let mut total: Integer = 0.into();
    for (&(i, j), coefficient) in terms {
        total = total.plus(&coefficient.times(&sums[i])?.times(&sums[j])?)?;
    }
    Ok(total)
}

impl Reduction {
    /// The expression multiplied out, or None if that is long.
    fn polynomial(&self) -> Result<Option<Terms>, String> {
        let mut all: Vec<Terms> = Vec::with_capacity(self.nodes.len());
        for &op in &self.nodes {
            let mut terms = Terms::new();
            let mut add = |key, value: Integer| -> Result<(), String> {
                let old = terms.entry(key).or_insert_with(|| 0.into());
                *old = old.plus(&value)?;
                Ok(())
            };
            match op {
                Op::Read(axis) => add([(1, 0), (0, 1)][axis], 1.into())?,
                Op::Add(a, b) | Op::Sub(a, b) => {
                    for (&key, value) in &all[a] {
                        add(key, value.clone())?;
                    }
                    let sign: Integer = if matches!(op, Op::Add(..)) { 1 } else { -1 }.into();
                    for (&key, value) in &all[b] {
                        add(key, value.times(&sign)?)?;
                    }
                }
                Op::Mul(a, b) => {
                    if all[a].len().saturating_mul(all[b].len()) > MAX_TERMS {
                        return Ok(None);
                    }
                    for (&(i, j), x) in &all[a] {
                        for (&(k, l), y) in &all[b] {
                            add((i + k, j + l), x.times(y)?)?;
                        }
                    }
                }
            }
            terms.retain(|_, value| value.sign() != 0);
            if terms.len() > MAX_TERMS || terms.keys().any(|&(i, j)| i.max(j) > MAX_POWER) {
                return Ok(None);
            }
            all.push(terms);
        }
        Ok(all.pop())
    }

    fn loops(&self, xs: &[Integer]) -> Result<Integer, String> {
        let mut slots: Vec<Integer> = vec![0.into(); self.nodes.len()];
        let mut sum: Integer = 0.into();
        for x in xs {
            let inner = if self.axes.len() == 2 { xs } else { std::slice::from_ref(x) };
            for y in inner {
                for (id, &op) in self.nodes.iter().enumerate() {
                    slots[id] = match op {
                        Op::Read(axis) => [x, y][axis].clone(),
                        Op::Add(a, b) => slots[a].plus(&slots[b])?,
                        Op::Sub(a, b) => slots[a].minus(&slots[b])?,
                        Op::Mul(a, b) => slots[a].times(&slots[b])?,
                    };
                }
                sum = sum.plus(slots.last().expect("an expression"))?;
            }
        }
        Ok(sum)
    }
}

#[test]
fn both_ways_agree() {
    let whole = |xs: &[i64]| xs.iter().map(|&x| x.into()).collect::<Vec<Integer>>();
    for source in [
        "(xs[i] - xs[j])²",
        "xs[i] × xs[j] + xs[i]",
        "(xs[i] + xs[j]) × (xs[i] + xs[j])² - xs[j]²",
        "xs[i] - xs[i]",
        "((xs[i] - xs[j])² + (xs[j] - xs[i])²)²",
    ] {
        let program = Program::parse(&format!("f(xs) ← ∑i,j {source}")).unwrap();
        for xs in [
            &[][..],
            &[7],
            &[i64::MAX, i64::MIN, 3],
            &[1 << 40, -(1 << 41), 5, 0, i64::MIN],
        ] {
            let xs = whole(xs);
            assert_eq!(program.exact(&xs), program.fields[0].1.loops(&xs), "{source}");
        }
    }
}

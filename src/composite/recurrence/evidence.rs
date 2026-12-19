use super::*;
use std::fmt::Write;

pub(in crate::composite) fn export_rolling(g: &Graph, id: usize, out: &mut String) {
    let mut expr = String::from("x");
    let mut window = false;
    for node in &g.nodes {
        expr = match node.op {
            Op::Stage(Window(w)) => {
                window = true;
                format!("(rolling {expr} {w})")
            }
            Op::Stage(Lag(k)) => format!("(diff {expr} {k})"),
            Op::Abs => format!("(fun i => Int.ofNat (Int.natAbs ({expr} i)))"),
            Op::Sign => format!("(fun i => Int.sign ({expr} i))"),
            _ => unreachable!(),
        };
    }
    if window {
        let source = expr.replace("(rolling ", "(windows ");
        writeln!(out,"namespace Streams\ntheorem rollingPlan{id} (x : Nat → Int) :\n    {expr} = {source} := by\n  simp only [rolling_eq]\nend Streams").unwrap();
    }
}

// Independent check: apply the original operators to a unit impulse at
// the right edge, with zeros on both sides. Reversing gives every weight.
pub(super) fn response(stages: &[Stage], shrink: usize) -> Vec<i128> {
    let mut xs = vec![0i128; 2 * shrink + 1];
    xs[shrink] = 1;
    for &s in stages {
        xs = match s {
            Lag(k) => xs.iter().skip(k).zip(&xs).map(|(b, a)| b - a).collect(),
            Window(w) => {
                let mut prefix = vec![0];
                for &x in &xs {
                    prefix.push(prefix.last().unwrap() + x);
                }
                prefix.windows(w + 1).map(|p| p[w] - p[0]).collect()
            }
            _ => unreachable!(),
        };
    }
    xs.reverse();
    xs
}

impl Candidate {
    fn dense(&self, len: usize) -> Vec<i64> {
        let mut weights = vec![0; len + self.order];
        for &(k, c) in &self.taps {
            weights[k] = c;
        }
        weights
    }
    pub(super) fn valid(&self, expected: &[i128]) -> bool {
        if self.order > MAX_ORDER
            || self.taps.windows(2).any(|p| p[0].0 >= p[1].0)
            || self
                .taps
                .iter()
                .any(|&(k, _)| k >= expected.len() + self.order)
        {
            return false;
        }
        let mut weights = self
            .dense(expected.len())
            .into_iter()
            .map(i128::from)
            .collect::<Vec<_>>();
        for _ in 0..self.order {
            for i in 1..weights.len() {
                let Some(v) = weights[i].checked_add(weights[i - 1]) else {
                    return false;
                };
                weights[i] = v;
            }
            if weights.pop() != Some(0) {
                return false;
            }
        }
        weights == expected
    }
}

impl Plans {
    pub fn export(&self, index: impl std::fmt::Display, out: &mut String) -> Result<(), String> {
        if self.shrink > 127 {
            return Err("recurrence proof export limited to 128 weights".into());
        }
        let mut kernel = "[1]".to_owned();
        let mut source = "x".to_owned();
        for &s in &self.stages {
            match s {
                Window(w) => {
                    kernel = format!("(window {kernel} {w})");
                    source = format!("(fun i => box {source} i {w})");
                }
                Lag(k) => {
                    kernel = format!("(lag {kernel} {k})");
                    source = format!("(diff {source} {k})");
                }
                _ => unreachable!(),
            }
        }
        let mut laws = vec!["identity"];
        if self.stages.iter().any(|s| matches!(s, Window(_))) {
            laws.push("windowFun");
        }
        if self.stages.iter().any(|s| matches!(s, Lag(_))) {
            laws.push("dotLag");
        }
        let laws = laws.join(",");
        writeln!(
            out,
            "
namespace Recurrence.P{index}
open Streams
set_option maxHeartbeats 4000000
set_option maxRecDepth 4096
def base : Kernel := {:?}
theorem original (x : SeqI) : dot base x = {source} := by
  have h : base = {kernel} := by decide +kernel
  rw [h]
  simp only [{laws}]",
            response(&self.stages, self.shrink)
        )
        .unwrap();
        for c in &self.candidates {
            let d = c.order;
            writeln!(
                out,
                "
def weights{d} : Kernel := {:?}
theorem order{d} (n : Nat) (x : SeqI) (hx : ∀ j, n ≤ j → x j = 0) :
    recover n {d} (dot weights{d} x) = {source} := by
  have h : weights{d} = delta base {d} := by decide +kernel
  rw [h,restore base {d} n x hx,original]
#print axioms order{d}",
                c.dense(self.shrink + 1)
            )
            .unwrap();
        }
        writeln!(out, "end Recurrence.P{index}").unwrap();
        Ok(())
    }
}

#[test]
fn reject_changed_weight_or_missing_tail() {
    let mut c = Candidate {
        order: 1,
        taps: vec![(0, 1), (5, -1)],
    };
    assert!(c.valid(&[1; 5]));
    c.taps[1].1 = 1;
    assert!(!c.valid(&[1; 5]));
    c.taps.pop();
    assert!(!c.valid(&[1; 5]));
}

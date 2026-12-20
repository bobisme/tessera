//! Compile relative requirements into two pointwise extremal array programs.
//! No search over output values at execution time.
use std::fmt::Write;
mod conflict;
pub use conflict::{
    Allowance, AlternatingInterview, Boundary, Choice, Conflict, CutChallenge, CutFormula,
    DecisionBlock, InternalInterview, Interview, LayerInterview, Limit, MiddleInterview, Optima,
    QuestionBook, QuestionTree, Repair, Replay, Separator, WeightedRepair, WidthInterview,
};
mod scan;
pub use scan::{BoundsPlan, Strategy, scan};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Input(usize),
    Output(usize),
}

/// `min <= to - from <= max`, evaluated as a mathematical difference.
#[derive(Clone, Copy, Debug)]
pub struct Difference {
    pub from: Slot,
    pub to: Slot,
    pub min: i64,
    pub max: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    Impossible,
    Unique(Vec<i64>),
    Ambiguous {
        lower: Vec<i64>,
        upper: Vec<i64>,
        ask: usize,
    },
}

/// Each row is an extremum of shifted input elements and a constant.
#[derive(Debug)]
struct Row {
    constant: i128,
    terms: Vec<(usize, i128)>,
}

impl Row {
    fn evaluate(&self, x: &[i64], lower: bool) -> i128 {
        self.terms.iter().fold(self.constant, |a, &(i, b)| {
            let v = i128::from(x[i]) + b;
            if lower { a.max(v) } else { a.min(v) }
        })
    }

    fn lean(&self, op: &str) -> String {
        self.terms
            .iter()
            .fold(format!("({})", self.constant), |a, (i, b)| {
                format!("({op} {a} (_x{i} + ({b})))")
            })
    }
}

#[derive(Debug)]
pub struct BoundsProgram {
    inputs: usize,
    rules: Vec<Difference>,
    lower: Vec<Row>,
    upper: Vec<Row>,
}

impl BoundsProgram {
    /// Output values range over all i64s. A constant zero node encodes
    /// those endpoints, so even disconnected outputs have finite bounds.
    pub fn compile(inputs: usize, outputs: usize, rules: &[Difference]) -> Result<Self, String> {
        if outputs == 0 {
            return Err("expected at least one output".into());
        }
        let n = inputs
            .checked_add(outputs)
            .and_then(|v| v.checked_add(1))
            .ok_or("too many slots")?;
        let index = |slot| match slot {
            Slot::Input(i) if i < inputs => Ok(i + 1),
            Slot::Output(i) if i < outputs => Ok(inputs + 1 + i),
            _ => Err(format!("unknown slot {slot:?}")),
        };
        let mut d = Vec::new();
        d.try_reserve_exact(n.checked_mul(n).ok_or("too many slots")?)
            .map_err(|_| "bound matrix too large")?;
        d.resize(n * n, None);
        let mut edge = |i: usize, j: usize, w: i128| {
            let cell = &mut d[i * n + j];
            *cell = Some(cell.map_or(w, |old: i128| old.min(w)));
        };
        for i in 0..n {
            edge(i, i, 0);
        }
        for i in inputs + 1..n {
            edge(0, i, i64::MAX.into());
            edge(i, 0, -i128::from(i64::MIN));
        }
        for r in rules {
            let (a, b) = (index(r.from)?, index(r.to)?);
            edge(a, b, r.max.into());
            edge(b, a, -i128::from(r.min));
        }
        // d[i,j] is an upper bound on value[j] - value[i]. For an
        // inconsistent cycle no input can work. Stop before its weights
        // grow; the final source checks below reject every assignment.
        'closure: for k in 0..n {
            for i in 0..n {
                let Some(a) = d[i * n + k] else { continue };
                for j in 0..n {
                    let Some(b) = d[k * n + j] else { continue };
                    let w = a.checked_add(b).ok_or("path weight overflow")?;
                    if i == j && w < 0 {
                        break 'closure;
                    }
                    let cell = &mut d[i * n + j];
                    if cell.is_none_or(|old| old > w) {
                        *cell = Some(w);
                    }
                }
            }
        }
        let rows = |lower: bool| {
            (inputs + 1..n)
                .map(|i| {
                    let offset = |j: usize| {
                        if lower {
                            d[i * n + j].map(|v| -v)
                        } else {
                            d[j * n + i]
                        }
                    };
                    Row {
                        constant: offset(0).unwrap(),
                        terms: (1..=inputs)
                            .filter_map(|j| offset(j).map(|v| (j - 1, v)))
                            .collect(),
                    }
                })
                .collect()
        };
        Ok(Self {
            inputs,
            rules: rules.to_vec(),
            lower: rows(true),
            upper: rows(false),
        })
    }

    fn accepts(rules: &[Difference], x: &[i64], y: &[i64]) -> bool {
        let value = |s| {
            i128::from(match s {
                Slot::Input(i) => x[i],
                Slot::Output(i) => y[i],
            })
        };
        rules.iter().all(|r| {
            (i128::from(r.min)..=i128::from(r.max)).contains(&(value(r.to) - value(r.from)))
        })
    }

    pub fn run(&self, x: &[i64]) -> Result<Answer, String> {
        if x.len() != self.inputs {
            return Err("wrong input length".into());
        }
        let eval = |rows: &[Row], low| {
            rows.iter()
                .map(|row| i64::try_from(row.evaluate(x, low)))
                .collect::<Result<Vec<_>, _>>()
        };
        let (Ok(lower), Ok(upper)) = (eval(&self.lower, true), eval(&self.upper, false)) else {
            return Ok(Answer::Impossible);
        };
        if !Self::accepts(&self.rules, x, &lower) || !Self::accepts(&self.rules, x, &upper) {
            return Ok(Answer::Impossible);
        }
        Ok(Answer::extrema(lower, upper))
    }
}

impl Answer {
    fn extrema(lower: Vec<i64>, upper: Vec<i64>) -> Self {
        let mut widest = 0;
        let mut ask = 0;
        for (i, (&a, &b)) in lower.iter().zip(&upper).enumerate() {
            if a.abs_diff(b) > widest {
                widest = a.abs_diff(b);
                ask = i;
            }
        }
        if widest == 0 {
            Answer::Unique(lower)
        } else {
            Answer::Ambiguous { lower, upper, ask }
        }
    }
}

impl BoundsProgram {
    /// Standalone Lean proof for all input assignments. Check both
    /// synthesized arrays against the original rules and bound every
    /// other admissible output between them, component by component.
    pub fn lean(&self) -> String {
        let name = |s| match s {
            Slot::Input(i) => format!("_x{i}"),
            Slot::Output(i) => format!("y{i}"),
        };
        let xs = (0..self.inputs)
            .map(|i| name(Slot::Input(i)))
            .collect::<Vec<_>>()
            .join(" ");
        let ys = (0..self.lower.len())
            .map(|i| name(Slot::Output(i)))
            .collect::<Vec<_>>();
        let mut rules = ys
            .iter()
            .map(|y| format!("{} ≤ {y} ∧ {y} ≤ {}", i64::MIN, i64::MAX))
            .collect::<Vec<_>>();
        for r in &self.rules {
            let (a, b) = (name(r.from), name(r.to));
            rules.push(format!("{} ≤ {b} - {a} ∧ {b} - {a} ≤ {}", r.min, r.max));
        }
        // Include unconstrained inputs without introducing unused binders.
        let inputs = if xs.is_empty() {
            String::new()
        } else {
            format!("({xs} : Int)")
        };
        let y = ys.join(" ");
        let mut s = format!(
            "import Std\nnamespace Bounds\nset_option maxHeartbeats 5000000\ndef fits {inputs} ({y} : Int) : Prop :=\n  {}\n",
            rules.join(" ∧\n  ")
        );
        let mut bounds = vec![];
        for (label, rows, op) in [("lo", &self.lower, "max"), ("hi", &self.upper, "min")] {
            for (i, row) in rows.iter().enumerate() {
                writeln!(s, "def {label}{i} {inputs} : Int := {}", row.lean(op)).unwrap();
            }
        }
        let args = |prefix: &str, sep: &str| {
            (0..ys.len())
                .map(|i| format!("({prefix}{i} {xs})"))
                .collect::<Vec<_>>()
                .join(sep)
        };
        let (lo, hi) = (args("lo", " "), args("hi", " "));
        let defs = (0..ys.len())
            .map(|i| format!("lo{i}, hi{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        for (i, v) in ys.iter().enumerate() {
            bounds.push(format!("lo{i} {xs} ≤ {v} ∧ {v} ≤ hi{i} {xs}"));
        }
        let agree = (0..ys.len())
            .map(|i| format!("lo{i} {xs} = hi{i} {xs}"))
            .collect::<Vec<_>>()
            .join(" ∧ ");
        let fixed = (0..ys.len())
            .map(|i| format!("y{i} = lo{i} {xs}"))
            .collect::<Vec<_>>()
            .join(" ∧ ");
        let values = ys.join(", ");
        let witnesses = args("lo", ", ");
        let sandwich = bounds.join(" ∧\n  ");
        writeln!(
            s,
            r#"theorem extrema {inputs} ({y} : Int) (h : fits {xs} {y}) :
  fits {xs} {lo} ∧ fits {xs} {hi} ∧
  {sandwich} := by
  simp only [fits, {defs}] at h ⊢
  repeat' constructor
  all_goals omega

theorem feasible {inputs} :
    (∃ {y} : Int, fits {xs} {y}) ↔ (fits {xs} {lo} ∧ fits {xs} {hi}) := by
  constructor
  · rintro ⟨{values}, h⟩
    have e := extrema {xs} {y} h
    exact ⟨e.1, e.2.1⟩
  · intro h
    exact ⟨{witnesses}, h.1⟩

theorem forced {inputs} ({y} : Int) (h : fits {xs} {y})
    (same : {agree}) : {fixed} := by
  have b := (extrema {xs} {y} h).2.2
  repeat' constructor
  all_goals omega
#print axioms feasible
#print axioms forced
end Bounds"#
        )
        .unwrap();
        s
    }
}

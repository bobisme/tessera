use super::*;

fn power(x: &str, n: usize) -> String {
    match n {
        0 => "1".into(),
        // Keep ^1 explicit: Lean can eta-reduce `fun x => c * x` before
        // the scale rewrite sees a product inside the lambda.
        _ => format!("({x} ^ {n})"),
    }
}
fn moment(i: usize) -> String {
    if i == 0 {
        return "(total xs (fun _ => 1))".into();
    }
    format!("(total xs (fun x => {}))", power("x", i))
}
impl Plan<'_> {
    /// Export the original expression and the actual normalized coefficients.
    /// Keep the pre-symmetry terms for the pointwise equality.
    pub fn lean(&self) -> Result<String, String> {
        self.lean_with_state(None)
    }
    pub(super) fn lean_with_state(&self, state: Option<(&str, bool)>) -> Result<String, String> {
        let mut out = include_str!("../../verification/Indexed.lean").to_owned();
        if state.is_some() {
            out.push_str(
                include_str!("../../verification/Sliding.lean")
                    .trim_start_matches("import Indexed"),
            );
        }
        out.push_str("\nnamespace Indexed\n");
        for (index, ((_, r), field)) in self.program.fields.iter().zip(&self.fields).enumerate() {
            let mut expr: Vec<String> = vec![];
            for &op in &r.nodes {
                let text = match op {
                    Op::Read(k) => ["x", "y"][k].into(),
                    Op::Add(a, b) => format!("({} + {})", expr[a], expr[b]),
                    Op::Sub(a, b) => format!("({} - {})", expr[a], expr[b]),
                    Op::Mul(a, b) => format!("({} * {})", expr[a], expr[b]),
                };
                if text.len() > 8192 {
                    return Err("indexed proof term too large".into());
                }
                expr.push(text);
            }
            let pair = field.axes == 2;
            let (op, args) = if pair {
                ("pairs", "x y")
            } else {
                ("total", "x")
            };
            let mut expanded = vec![];
            for ((i, j), c) in r.expand().unwrap().terms {
                let mut term = format!("({c}) * {}", power("x", i));
                if pair {
                    write!(term, " * {}", power("y", j)).unwrap();
                }
                expanded.push(term);
            }
            if expanded.is_empty() {
                expanded.push(if pair {
                    "0 * (x ^ 1) * (y ^ 1)".into()
                } else {
                    "0 * (x ^ 1)".into()
                });
            }
            let mut answer = vec![];
            for (&(i, j), c) in &field.terms {
                let mut term = format!("({c}) * {}", moment(i));
                if pair {
                    write!(term, " * {}", moment(j)).unwrap();
                }
                answer.push(term);
            }
            if answer.is_empty() {
                answer.push("0".into());
            }
            let body = expr.last().unwrap();
            let binders = match (
                pair,
                r.nodes.contains(&Op::Read(0)),
                r.nodes.contains(&Op::Read(1)),
            ) {
                (true, false, _) => "_x y",
                (true, _, false) => "x _y",
                _ => args,
            };
            let ordered = if pair {
                format!("orderedPairs xs (fun {binders} => {body})")
            } else {
                format!("xs.map (fun x => {body})")
            };
            let bridge = if pair {
                "orderedTotal"
            } else {
                "← total.eq_def"
            };
            let normal = expanded.join(" + ");
            let result = answer.join(" + ");
            let rules = match (pair, expanded.len() > 1) {
                (true, true) => "pairsAdd, separate",
                (true, false) => "separate",
                (false, true) => "totalAdd, scale",
                (false, false) => "scale",
            };
            writeln!(
                out,
                "
theorem field{index} (xs : List Int) :
    {op} xs (fun {binders} => {body}) = {result} := by
  have h : (fun {binders} : Int => {body}) = (fun {args} : Int => {normal}) := by
    funext {args}
    grind
  rw [h]
  simp only [{rules}]
  <;> grind
#print axioms field{index}

theorem checkedField{index} (xs : List Int) (e : PrefixEvidence ({ordered})) :
    checkedSum 0 ({ordered}) = some ({result}) := by
  rw [safeSum e, {bridge}, field{index}]"
            )
            .unwrap();
            if let Some((candidate, combined)) = state {
                let finish = if field.terms.is_empty() {
                    ""
                } else if combined {
                    "\n  simp only [totalAdd, scale]\n  <;> grind"
                } else {
                    "\n  simp only [scale]\n  <;> grind"
                };
                writeln!(
                    out,
                    "
theorem discovered (xs : List Int) (e : PrefixEvidence ({ordered})) :
    checkedSum 0 ({ordered}) = some ({candidate}) := by
  rw [checkedField{index} xs e]{finish}
#print axioms discovered"
                )
                .unwrap();
            }
            if field.centered {
                let shift = |s: &str| s.replace("(x ^", "((x-c) ^").replace("(y ^", "((y-c) ^");
                let shifted = shift(&normal);
                let answer = shift(&result);
                writeln!(
                    out,
                    "
theorem centered{index} (xs : List Int) (c : Int) :
    pairs xs (fun {binders} => {body}) = {answer} := by
  have h : (fun {binders} : Int => {body}) = (fun x y : Int => {shifted}) := by
    funext x y
    grind
  rw [h]
  simp only [{rules}]
  <;> grind
#print axioms centered{index}

theorem checkedCentered{index} (xs : List Int) (c : Int) (e : PrefixEvidence ({ordered})) :
    checkedSum 0 ({ordered}) = some ({answer}) := by
  rw [safeSum e, orderedTotal, centered{index} xs c]"
                )
                .unwrap();
            }
        }
        out.push_str("end Indexed\n");
        Ok(out)
    }
}

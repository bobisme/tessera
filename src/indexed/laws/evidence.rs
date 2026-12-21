use super::*;
use crate::indexed::Op;

fn foundation() -> String {
    let mut text = include_str!("../../../verification/Indexed.lean").to_owned();
    text.push_str(
        include_str!("../../../verification/Finite.lean").trim_start_matches("import Indexed"),
    );
    text.push_str(
        include_str!("../../../verification/Conjecture.lean").trim_start_matches("import Finite"),
    );
    text
}

impl Conjecture {
    // Emit the statement from the conjecture itself, independently of
    // the Rust expansion checker. Even a false conjecture can be exported.
    fn proof(&self, source: &str, behavioral: bool) -> String {
        let mut text = foundation();
        if behavioral {
            text.push_str(
                include_str!("../../../verification/Spread.lean")
                    .trim_start_matches("import Conjecture"),
            );
        }
        let mut kernel = Vec::new();
        let mut result = Vec::new();
        for (&(i, j), &c) in &self.terms {
            kernel.push(format!("({c}) * (x ^ {i}) * (y ^ {j})"));
            result.push(format!(
                "({c}) * total xs (fun x => x ^ {i}) * total xs (fun y => y ^ {j})"
            ));
        }
        if kernel.is_empty() {
            kernel.push("0 * (x ^ 1) * (y ^ 1)".into());
            result.push("0".into());
        }
        let rules = if kernel.len() > 1 {
            "pairsAdd, separate"
        } else {
            "separate"
        };
        let kernel = kernel.join(" + ");
        let result = result.join(" + ");
        text += &format!(
            r#"
namespace Indexed.Discovery
set_option maxHeartbeats 4000000
set_option maxRecDepth 4096
def target (x y : Int) : Int := {source}
theorem identity (xs : List Int) : pairs xs target = {result} := by
  have h : ∀ x y, target x y + target y x =
      (fun x y : Int => {kernel}) x y + (fun x y : Int => {kernel}) y x := by
    intro x y
    unfold target
    grind
  rw [localPairs target (fun x y => {kernel}) h]
  simp only [{rules}]
  <;> grind
theorem checkedIdentity (xs : List Int) (e : PrefixEvidence (orderedPairs xs target)) :
    checkedSum 0 (orderedPairs xs target) = some ({result}) := by
  rw [safeSum e, orderedTotal, identity]
#print axioms identity
"#
        );
        if behavioral {
            text += &format!(
                r#"
theorem fromProperties (F : List Int → Int) (spec : SpreadSpec F)
    (law : Pairwise F) (xs : List Int) : F xs = {result} := by
  rw [spreadUnique spec spreadSpec law spreadPairwise]
  exact identity xs
#print axioms fromProperties
"#
            );
        }
        text += "end Indexed.Discovery\n";
        text
    }

    pub fn lean_spread(&self) -> String {
        self.proof("x*x - x*y", true)
    }
    pub fn lean(&self, p: &Program) -> Result<String, String> {
        let [(_, r)] = p.fields.as_slice() else {
            return Err("one source required".into());
        };
        if r.axes.len() != 2 {
            return Err("pair source required".into());
        }
        // Name each distinct subexpression once. A source that repeats a
        // subexpression, such as a coefficient spelled by doubling, would
        // otherwise give Lean one binding per copy.
        let mut names: std::collections::HashMap<(u8, usize, usize), usize> = Default::default();
        let mut canonical = Vec::with_capacity(r.nodes.len());
        let mut body = String::new();
        for op in &r.nodes {
            let c = |a: &usize| canonical[*a];
            let (key, expr) = match op {
                Op::Read(k) => ((0, *k, 0), ["x", "y"][*k].to_owned()),
                Op::Add(a, b) => ((1, c(a), c(b)), format!("v{}+v{}", c(a), c(b))),
                Op::Sub(a, b) => ((2, c(a), c(b)), format!("v{}-v{}", c(a), c(b))),
                Op::Mul(a, b) => ((3, c(a), c(b)), format!("v{}*v{}", c(a), c(b))),
            };
            let next = names.len();
            let name = *names.entry(key).or_insert_with(|| {
                body += &format!("\n  let v{next} := {expr}");
                next
            });
            canonical.push(name);
        }
        body += &format!("\n  v{}", canonical.last().ok_or("empty source")?);
        Ok(self.proof(&body, false))
    }
}

use super::*;

impl DomainPlan<'_> {
    // Check the *full* alphabet, not just representatives. The diagonal
    // is included, since cancelling off-diagonal terms do not determine it.
    pub fn lean(&self) -> Result<String, String> {
        let mut out = include_str!("../../../verification/Indexed.lean").to_owned();
        out.push_str(
            include_str!("../../../verification/Finite.lean").trim_start_matches("import Indexed"),
        );
        let alphabet = (0..self.classes.len())
            .map(|i| self.lo + i as i64)
            .collect::<Vec<_>>();
        writeln!(out,"\nnamespace Indexed.Example\nset_option maxRecDepth 4096\nset_option maxHeartbeats 4000000\ndef alphabet : List Int := {alphabet:?}\ndef classes : List Nat := {:?}\ndef h : List (List Int) := {:?}\ndef idx (x : Int) := classes[(x-({})).toNat]!\ndef f (x y : Int) : Int :=",self.classes,self.h,self.lo).unwrap();
        let nodes = &self.program.fields[0].1.nodes;
        for (i, op) in nodes.iter().enumerate() {
            let term = match op {
                Op::Read(k) => ["x", "y"][*k].to_owned(),
                Op::Add(a, b) => format!("v{a}+v{b}"),
                Op::Sub(a, b) => format!("v{a}-v{b}"),
                Op::Mul(a, b) => format!("v{a}*v{b}"),
            };
            writeln!(out, "  let v{i} := {term}").unwrap();
        }
        writeln!(out, "  v{}\n", nodes.len() - 1).unwrap();
        out.push_str(
            r#"
theorem profiles : ∀ x ∈ alphabet, ∀ y ∈ alphabet,
    h[idx x]![idx y]! = f x y + f y x := by
  have hh : (alphabet.all fun x => alphabet.all fun y =>
      h[idx x]![idx y]! == f x y + f y x) = true := by decide +kernel
  simpa only [List.all_eq_true, beq_iff_eq] using hh
"#,
        );
        if let Some(t) = &self.table
            && alphabet.len().saturating_pow(self.width as u32) <= 512
            && self.width <= 16
        {
            writeln!(
                out,
                r#"
def weights : List Int := {:?}
def values : List Int := {:?}
def weight (x : Int) := weights[idx x]!
theorem lookup (xs : List Int) (len : xs.length = {}) (dom : ∀ x ∈ xs, x ∈ alphabet) :
    values[(total xs weight).toNat]? = some (pairs xs f) := by
  have hh : ((words alphabet {}).all fun ys =>
      values[(total ys weight).toNat]? == some (pairs ys f)) = true := by decide +kernel
  have hx := coversWords alphabet xs dom
  rw [len] at hx
  exact beq_iff_eq.mp (List.all_eq_true.mp hh xs hx)
"#,
                t.weights, t.values, self.width, self.width
            )
            .unwrap();
        } else if self.table.is_some() {
            out.push_str(
                "-- Lookup values checked by Rust only; exhaustive Lean export exceeds budget.\n",
            );
        }
        out.push_str("end Indexed.Example\n");
        Ok(out)
    }
}

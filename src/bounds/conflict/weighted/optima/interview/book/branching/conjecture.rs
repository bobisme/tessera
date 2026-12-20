//! Infer a threshold from optimal depths. Training scores every flip
//! directly. Replay reconstructs the boundary from the target inequalities.
use super::super::QuestionBook;
use super::{Choice, DecisionBlock, Order, Orders, QuestionTree, bits};
use crate::bounds::{BoundsPlan, Difference, Slot};
use std::process::Command;

/// Predict high when `a * predecessors + b * successors >= threshold`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CutFormula {
    pub a: i16,
    pub b: i16,
    pub threshold: i16,
}

/// A checked failure of the current formula to attain the optimal depth.
/// Outputs 0..below precede the center at `below`; the rest follow it.
#[derive(Debug, Clone)]
pub struct CutChallenge {
    pub below: usize,
    pub above: usize,
    pub tree: QuestionTree,
    pub previous: CutFormula,
    pub revised: CutFormula,
}

#[derive(Debug, Clone)]
pub struct Boundary {
    pub formula: CutFormula,
    /// One representative per fixed-offset component.
    pub schedule: Vec<(usize, i64)>,
    /// Each of these outputs can flip without changing other components.
    pub necessary: Vec<usize>,
}

impl CutFormula {
    fn high(self, o: &Order, i: usize) -> bool {
        self.predict(
            o.below[i].count_ones() as usize,
            o.above[i].count_ones() as usize,
        )
    }

    fn predict(self, p: usize, s: usize) -> bool {
        i32::from(self.a) * p as i32 + i32::from(self.b) * s as i32 >= i32::from(self.threshold)
    }

    /// A counterexample to the desired lower bound rejects this candidate.
    pub fn explains(self, tree: &QuestionTree) -> bool {
        self.flips(tree) == Some(tree.depth())
    }

    /// Number of legal single flips, or None for an infeasible prediction.
    pub fn flips(self, tree: &QuestionTree) -> Option<usize> {
        let o = &tree.order;
        let high = bits(o.all)
            .filter(|&i| self.high(o, i))
            .fold(0u64, |m, i| m | (1 << i));
        let valid = |m: u64| bits(m).all(|j| o.above[j] & !m == 0);
        valid(high).then(|| bits(o.all).filter(|&i| valid(high ^ (1 << i))).count())
    }

    /// Smallest coefficient norm first. Every distinct threshold partition
    /// on the training rows has a representative at an observed score or
    /// just above it. Coefficients are restricted to -2..=2.
    pub fn conjecture(trees: &[&QuestionTree]) -> Option<Self> {
        Self::fits(trees).next()
    }

    fn fits(trees: &[&QuestionTree]) -> impl Iterator<Item = Self> {
        let mut candidates = vec![];
        for a in -2i16..=2 {
            for b in -2i16..=2 {
                if a == 0 && b == 0 {
                    continue;
                }
                let mut thresholds = std::collections::BTreeSet::from([0]);
                for tree in trees {
                    let o = &tree.order;
                    for i in bits(o.all) {
                        let score =
                            a * o.below[i].count_ones() as i16 + b * o.above[i].count_ones() as i16;
                        thresholds.extend([score, score + 1]);
                    }
                }
                candidates.extend(
                    thresholds
                        .into_iter()
                        .map(|threshold| Self { a, b, threshold }),
                );
            }
        }
        candidates.sort_by_key(|f| (f.a.abs() + f.b.abs(), f.threshold.abs()));
        candidates
            .into_iter()
            .filter(move |f| !trees.is_empty() && trees.iter().all(|t| f.explains(t)))
    }

    /// Search single-center orders in increasing size. None means no
    /// distinguishing example in this family for the fitted candidates.
    /// Exhausting the exact solver's pivot budget is a separate error.
    pub fn challenge(
        trees: &[&QuestionTree],
        max_outputs: usize,
        budget: usize,
    ) -> Result<Option<CutChallenge>, String> {
        if max_outputs > 64 {
            return Err("challenge supports at most 64 outputs".into());
        }
        let mut fits = Self::fits(trees);
        let Some(previous) = fits.next() else {
            return Ok(None);
        };
        let rivals: Vec<_> = fits.collect();
        for n in 3..=max_outputs {
            for below in 1..n - 1 {
                let above = n - 1 - below;
                // Screen by direct single flips before building a solver.
                // A different assignment alone need not improve the bound.
                let all = u64::MAX >> (64 - n);
                let center = 1u64 << below;
                let lower = center - 1;
                let upper = all ^ (lower | center);
                let valid = |m: u64| {
                    if m & center == 0 {
                        m & lower == 0
                    } else {
                        m & upper == upper
                    }
                };
                let score = |f: Self| {
                    let mut m = 0;
                    for (p, s, group) in [
                        (0, above + 1, lower),
                        (below, above, center),
                        (below + 1, 0, upper),
                    ] {
                        if f.predict(p, s) {
                            m |= group;
                        }
                    }
                    valid(m).then(|| bits(all).filter(|&i| valid(m ^ (1 << i))).count())
                };
                let old = score(previous);
                if !rivals.iter().any(|&r| score(r) > old) {
                    continue;
                }
                let rule = |from, to| Difference {
                    from,
                    to,
                    min: 0,
                    max: 1,
                };
                let mut rules: Vec<_> = (0..n)
                    .map(|i| rule(Slot::Input(0), Slot::Output(i)))
                    .collect();
                for i in 0..n {
                    if i != below {
                        rules.push(rule(Slot::Output(i.min(below)), Slot::Output(i.max(below))));
                    }
                }
                let plan = BoundsPlan::compile(1, n, &rules)?;
                let set = plan
                    .weighted_repair(&[0], &[])?
                    .optima(&plan, &[0], &[])?
                    .ok_or("empty challenge")?;
                let tree = QuestionBook::default()
                    .recursive(&set, 0, budget)?
                    .ok_or("challenge pivot budget exhausted")?;
                tree.verify(&set, 0)?;
                let mut augmented = trees.to_vec();
                augmented.push(&tree);
                let Some(revised) = Self::conjecture(&augmented) else {
                    continue;
                };
                if previous.flips(&tree) != old
                    || previous.explains(&tree)
                    || score(revised) != Some(tree.depth())
                {
                    return Err("challenge disagrees with exact search".into());
                }
                return Ok(Some(CutChallenge {
                    below,
                    above,
                    tree,
                    previous,
                    revised,
                }));
            }
        }
        Ok(None)
    }

    /// Standalone proof for arbitrary increasing predecessor and decreasing
    /// successor counts. The lower bound depends on the target boundary.
    pub fn lean(self) -> String {
        let Self { a, b, threshold } = self;
        let base = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/verification/QuestionBook.lean"
        ));
        format!(
            "{base}
namespace QuestionBook
def proposed (p s : Int) : Bool := decide (({threshold} : Int) ≤ ({a}) * p + ({b}) * s)
theorem ordered (p s q r : Int) (_hp : p < q) (_hs : r < s)
    (h : proposed p s = true) : proposed q r = true := by
  simp only [proposed, decide_eq_true_eq] at h ⊢
  omega
#print axioms ordered
theorem transfer {{α : Type}} [DecidableEq α] (edge : α → α → Prop)
    (p s : α → Int) (counts : ∀ i j, edge i j → p i < p j ∧ s j < s i)
    (t : Interview α) (coords : List α) (distinct : coords.Nodup)
    (identifies : ∀ y : α → Bool, (∀ i j, edge i j → y i = true → y j = true) →
      agrees (fun i => proposed (p i) (s i)) t y → (fun i => proposed (p i) (s i)) = y)
    (boundary : ∀ k ∈ coords,
      (∀ i, edge i k → proposed (p i) (s i) = false) ∧
      (∀ j, edge k j → proposed (p j) (s j) = true)) :
    coords.length ≤ (path (fun i => proposed (p i) (s i)) t).length := by
  apply boundary_lower edge _ _ t identifies coords distinct boundary
  intro i j e
  exact ordered _ _ _ _ (counts i j e).1 (counts i j e).2
#print axioms transfer
end QuestionBook
"
        )
    }

    /// Stronger than ordinary promotion: prove the center-first worst
    /// case is attained on all single-center orders, without a size cap.
    pub fn certify_centers(self) -> Result<(), String> {
        let mut source = self.lean();
        source.push_str(
            r#"
namespace QuestionBook
theorem centers {α : Type} [DecidableEq α] (l u : List α) (c : α)
    (dl : (c :: l).Nodup) (du : (c :: u).Nodup)
    (apart : ∀ i, i ∈ l → i ∉ u)
    (x : α → Bool)
    (low : ∀ i ∈ l, x i = proposed 0 (u.length + 1))
    (high : ∀ i ∈ u, x i = proposed (l.length + 1) 0)
    (mid : x c = proposed l.length u.length)
    (t : Interview α)
    (identifies : ∀ y : α → Bool,
      (∀ i ∈ l, y i = true → y c = true) →
      (∀ j ∈ u, y c = true → y j = true) →
      agrees x t y → x = y) :
    max l.length u.length + 1 ≤ (path x t).length := by
  have lo : ∀ i ∈ l, x i = false := by
    intro i h
    rw [low i h]
    simp [proposed] <;> omega
  have hi : ∀ i ∈ u, x i = true := by
    intro i h
    rw [high i h]
    simp [proposed] <;> omega
  let edge := fun i j => (i ∈ l ∧ j = c) ∨ (i = c ∧ j ∈ u)
  have valid : ∀ i j, edge i j → x i = true → x j = true := by
    unfold edge
    grind
  have unique : ∀ y, (∀ i j, edge i j → y i = true → y j = true) →
      agrees x t y → x = y := by
    intro y h
    exact identifies y (fun i a => h i c (.inl ⟨a,rfl⟩))
      (fun j b => h c j (.inr ⟨rfl,b⟩))
  have nl := (List.nodup_cons.mp dl).1
  have nu := (List.nodup_cons.mp du).1
  cases bit : x c with
  | true =>
    have ge : u.length ≤ l.length := by
      rw [bit] at mid
      simp [proposed] at mid
      omega
    rw [Nat.max_eq_left ge]
    apply boundary_lower edge x valid t unique (c :: l) dl
    unfold edge
    grind
  | false =>
    have ge : l.length ≤ u.length := by
      rw [bit] at mid
      simp [proposed] at mid
      omega
    rw [Nat.max_eq_right ge]
    apply boundary_lower edge x valid t unique (c :: u) du
    unfold edge
    grind
#print axioms centers
end QuestionBook
"#,
        );
        check_lean(source, "centers")
    }
}

impl QuestionBook {
    /// Opt-in promotion. A fit alone never updates the book.
    pub fn promote(&mut self, f: CutFormula, trees: &[&QuestionTree]) -> Result<(), String> {
        if trees.is_empty() || trees.iter().any(|t| !f.explains(t)) {
            return Err("formula does not explain all training depths".into());
        }
        if self.formulas.contains(&f) {
            return Ok(());
        }
        check_lean(f.lean(), "transfer")?;
        self.formulas.push(f);
        Ok(())
    }
    pub fn formulas(&self) -> &[CutFormula] {
        &self.formulas
    }
}

fn check_lean(source: String, theorem: &str) -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let path = dir.path().join("Cut.lean");
    std::fs::write(&path, source).map_err(|e| e.to_string())?;
    let out = Command::new("lean")
        .arg("-DwarningAsError=true")
        .arg(path)
        .output()
        .map_err(|e| e.to_string())?;
    let log = String::from_utf8_lossy(&out.stdout);
    if !out.status.success()
        || log.contains("sorryAx")
        || !log.contains(&format!("'QuestionBook.{theorem}'"))
    {
        return Err(format!(
            "Lean did not certify the formula: {log}{}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(())
}

impl Order {
    pub(in crate::bounds::conflict::weighted::optima::interview::book) fn boundary(
        &self,
        orders: &Orders,
        formulas: &[CutFormula],
        info: &mut DecisionBlock,
    ) -> Option<Boundary> {
        let mut best = None;
        for &formula in formulas {
            let mut high = 0u64;
            let mut schedule = vec![];
            for (i, &v) in self.vertices.iter().enumerate() {
                let bit = formula.high(self, i);
                if bit {
                    high |= 1 << i;
                }
                schedule.push((
                    v - 1,
                    i64::try_from(orders.minimum[v] + i128::from(bit)).ok()?,
                ));
            }
            // Check the assignment on every target comparison, then
            // check each flip: a high bit needs no high predecessor, and
            // a low bit needs no low successor.
            if bits(high).any(|i| self.above[i] & !high != 0) {
                continue;
            }
            let necessary: Vec<_> = bits(self.all)
                .filter(|&i| {
                    if high & (1 << i) != 0 {
                        self.below[i] & high == 0
                    } else {
                        self.above[i] & !high == 0
                    }
                })
                .map(|i| self.vertices[i] - 1)
                .collect();
            if necessary.len() > info.lower {
                info.lower = necessary.len();
                best = Some(Boundary {
                    formula,
                    schedule,
                    necessary,
                });
            }
        }
        // A low answer fixes every predecessor, a high answer every
        // successor. Ask each remaining component at most once.
        if best.is_some() {
            for i in bits(self.all) {
                let saved = self.below[i].count_ones().min(self.above[i].count_ones());
                let upper = self.vertices.len() - saved as usize;
                if upper < info.upper {
                    info.first = Choice::Output(self.vertices[i] - 1);
                    info.upper = upper;
                }
            }
        }
        best
    }
}

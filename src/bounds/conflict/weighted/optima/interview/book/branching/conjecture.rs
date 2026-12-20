//! Infer a threshold from optimal depths. Training scores every flip
//! directly. Replay reconstructs the boundary from the target inequalities.
use super::super::QuestionBook;
use super::{Choice, DecisionBlock, Order, Orders, QuestionTree, bits};
use std::process::Command;

/// Predict high when `a * predecessors + b * successors >= threshold`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CutFormula {
    pub a: i16,
    pub b: i16,
    pub threshold: i16,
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
        i32::from(self.a) * o.below[i].count_ones() as i32
            + i32::from(self.b) * o.above[i].count_ones() as i32
            >= i32::from(self.threshold)
    }

    /// A counterexample to the desired lower bound rejects this candidate.
    pub fn explains(self, tree: &QuestionTree) -> bool {
        let o = &tree.order;
        let high = bits(o.all)
            .filter(|&i| self.high(o, i))
            .fold(0u64, |m, i| m | (1 << i));
        let valid = |m: u64| bits(m).all(|j| o.above[j] & !m == 0);
        valid(high) && bits(o.all).filter(|&i| valid(high ^ (1 << i))).count() == tree.depth()
    }

    /// Smallest coefficient norm first. Every distinct threshold partition
    /// on the training rows has a representative at an observed score or
    /// just above it. Coefficients are restricted to -2..=2.
    pub fn conjecture(trees: &[&QuestionTree]) -> Option<Self> {
        if trees.is_empty() {
            return None;
        }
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
            .find(|f| trees.iter().all(|t| f.explains(t)))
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
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let path = dir.path().join("Cut.lean");
        std::fs::write(&path, f.lean()).map_err(|e| e.to_string())?;
        let out = Command::new("lean")
            .arg("-DwarningAsError=true")
            .arg(path)
            .output()
            .map_err(|e| e.to_string())?;
        let log = String::from_utf8_lossy(&out.stdout);
        if !out.status.success()
            || log.contains("sorryAx")
            || !log.contains("'QuestionBook.transfer'")
        {
            return Err(format!(
                "Lean did not certify the formula: {log}{}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        self.formulas.push(f);
        Ok(())
    }
    pub fn formulas(&self) -> &[CutFormula] {
        &self.formulas
    }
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

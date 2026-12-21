-- Why the interpreter may replace a checked fold with wrapped prefix sums.
-- See src/composite/scalars/data_plan/sorted_folds.rs.
namespace SortedFolds

/-- A fold that stops as soon as a running total leaves the limit. -/
def checked (limit : Nat) (g : Int → Int) : Int → List Int → Option Int
  | s, [] => some s
  | s, y :: ys =>
    if (s + g y).natAbs ≤ limit then checked limit g (s + g y) ys else none

/-- If the seed and all increments fit together, no step can fail. This
holds for the source order, although only a sorted copy was examined. -/
theorem never_fails (limit bound : Nat) (g : Int → Int) (ys : List Int) (s : Int)
    (each : ∀ y ∈ ys, (g y).natAbs ≤ bound)
    (reach : s.natAbs + ys.length * bound ≤ limit) :
    checked limit g s ys = some (s + (ys.map g).sum) := by
  induction ys generalizing s with
  | nil => simp [checked]
  | cons y ys ih =>
    have now := each y (by simp)
    have step : (ys.length + 1) * bound = ys.length * bound + bound := Nat.succ_mul _ _
    rw [List.length_cons, step] at reach
    have triangle : (s + g y).natAbs ≤ s.natAbs + (g y).natAbs := Int.natAbs_add_le _ _
    rw [checked, ite_eq_left (by omega), ih (s + g y) (fun z hz => each z (by simp [hz])) (by omega)]
    simp [Int.add_assoc]

/-- Sorting does not change the total. -/
theorem any_order (g : Int → Int) {xs ys : List Int} (p : xs.Perm ys) :
    (xs.map g).sum = (ys.map g).sum := by
  induction p with
  | nil => rfl
  | cons x _ ih => simp [ih]
  | swap => simp; omega
  | trans _ _ a b => exact a.trans b

/-- Consecutive ranges may be summed separately, each with its own rule. -/
theorem ranges (g h : Int → Int) (left right : List Int)
    (same : ∀ y ∈ left, g y = h y) :
    ((left ++ right).map g).sum = (left.map h).sum + (right.map g).sum := by
  rw [List.map_append, List.sum_append, List.map_congr_left same]

/-- Arithmetic mod 2^64 recovers a total that fits in Int. -/
theorem wrapped (total computed : Int)
    (low : -9223372036854775808 ≤ total) (high : total ≤ 9223372036854775807)
    (agree : computed.bmod 18446744073709551616 = total.bmod 18446744073709551616) :
    computed.bmod 18446744073709551616 = total := by
  rw [agree]
  exact Int.bmod_eq_of_le (by omega) (by omega)

#print axioms never_fails
#print axioms any_order
#print axioms ranges
#print axioms wrapped
end SortedFolds

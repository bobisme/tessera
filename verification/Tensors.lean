import Std

namespace TesseraTensors

-- No associativity or distributivity assumptions: every lane sees exactly
-- the same ordered operations, even for a rounding arithmetic.
theorem ordered_rows {α ι κ : Type} (step : α → ι → κ → α)
    (row : κ → α) (terms : List ι) (j : κ) :
    terms.foldl (fun r i c => step (r c) i c) row j =
      terms.foldl (fun x i => step x i j) (row j) := by
  induction terms generalizing row with
  | nil => rfl
  | cons i tail ih => exact ih (fun c => step (row c) i c)

-- If failure persists under each step, testing only the final value
-- detects every bad prefix. The IEEE interpretation is a premise.
theorem sticky_failure {α ι : Type} (step : α → ι → α) (bad : α → Prop)
    (sticky : ∀ x i, bad x → bad (step x i)) (x : α) (pre post : List ι)
    (h : bad (pre.foldl step x)) : bad ((pre ++ post).foldl step x) := by
  rw [List.foldl_append]
  generalize pre.foldl step x = y at *
  induction post generalizing y with
  | nil => exact h
  | cons i tail ih => exact ih _ (sticky y i h)

theorem diagonal_stride (i a b : Nat) : i * (a + b) = i*a + i*b := Nat.mul_add i a b

#print axioms ordered_rows
#print axioms sticky_failure
end TesseraTensors

import Std

namespace TesseraTypes

-- A shape-preserving polymorphic core. The checker predicts both success
-- and output length for this fragment, including strict take failures.
inductive Step (α : Type) where
  | rev
  | take (k : Nat)
  | map (f : α → α)
  | drop (k : Nat)

def shape (n : Nat) : Step α → Option Nat
  | .rev | .map _ => some n
  | .take k => if k ≤ n then some k else none
  | .drop k => some (n - k)

def run (xs : List α) : Step α → Option (List α)
  | .rev => some xs.reverse
  | .map f => some (xs.map f)
  | .take k => if k ≤ xs.length then some (xs.take k) else none
  | .drop k => some (xs.drop k)

theorem step_sound (xs : List α) (s : Step α) :
    (run xs s).map List.length = shape xs.length s := by
  cases s with
  | take k =>
    by_cases h : k ≤ xs.length
    · simp [run, shape, h, Nat.min_eq_left h]
    · simp [run, shape, h]
  | _ => simp [run, shape]

theorem pipeline_sound (xs : List α) (ss : List (Step α)) :
    (ss.foldlM run xs).map List.length = ss.foldlM shape xs.length := by
  induction ss generalizing xs with
  | nil => rfl
  | cons s ss ih =>
    simp only [List.foldlM_cons, ← step_sound xs s]
    cases run xs s with
    | none => rfl
    | some ys => exact ih ys

-- Arithmetic part of the sum rule for Int[0..255]. Every prefix also satisfies
-- the bound. The entry validator and machine code are separate obligations.
theorem byte_sum (xs : List Int) (h : ∀ x ∈ xs, 0 ≤ x ∧ x ≤ 255) :
    0 ≤ xs.sum ∧ xs.sum ≤ 255 * (xs.length : Int) := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    have hx := h x (by simp)
    have rest := ih (fun y hy => h y (by simp [hy]))
    simp only [List.sum_cons, List.length_cons, Int.natCast_add, Int.natCast_one]
    omega

theorem prefix_fits (xs : List Int) (h : ∀ x ∈ xs, 0 ≤ x ∧ x ≤ 255)
    (bound : 255 * (xs.length : Int) ≤ 9223372036854775807) (k : Nat) :
    0 ≤ (xs.take k).sum ∧ (xs.take k).sum ≤ 9223372036854775807 := by
  have p := byte_sum (xs.take k) (fun x hx => h x (List.mem_of_mem_take hx))
  rw [List.length_take] at p
  omega

#print axioms pipeline_sound
#print axioms prefix_fits
end TesseraTypes

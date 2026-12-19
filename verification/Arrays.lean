import Std

namespace TesseraArrays

abbrev Matrix (m n : Nat) := Fin m → Fin n → Int

def transpose (a : Matrix m n) : Matrix n m := fun i j => a j i

theorem transpose_twice (a : Matrix m n) : transpose (transpose a) = a := rfl

-- Transposing a row-major array changes strides [n,1] to [1,n].
theorem offset (i : Fin m) (j : Fin n) :
    j.val * 1 + i.val * n = i.val * n + j.val ∧
    i.val * n + j.val < m * n := by
  constructor
  · simp [Nat.add_comm]
  · have h := Nat.mul_le_mul_right n i.isLt
    rw [Nat.succ_mul] at h
    omega

-- The direct schedule folds one dot product per column. The row
-- schedule folds whole output rows, updating all columns at each k.
def dot (a : Matrix m k) (b : Matrix k n) (i : Fin m) (j : Fin n)
    (ts : List (Fin k)) (init : Int) : Int :=
  ts.foldl (fun s t => s + a i t * b t j) init

def updateRow (a : Matrix m k) (b : Matrix k n) (i : Fin m)
    (ts : List (Fin k)) (init : Fin n → Int) : Fin n → Int :=
  ts.foldl (fun row t j => row j + a i t * b t j) init

theorem row_order (a : Matrix m k) (b : Matrix k n) (i : Fin m) (j : Fin n)
    (ts : List (Fin k)) (init : Fin n → Int) :
    updateRow a b i ts init j = dot a b i j ts (init j) := by
  induction ts generalizing init with
  | nil => rfl
  | cons t ts ih => exact ih (fun j => init j + a i t * b t j)

-- A sum of at most k terms whose magnitudes are bounded by p fits
-- whenever k*p fits. Applies to every prefix, including cancellation.
theorem prefix_bound (p : Int) (xs : List Int)
    (h : ∀ x ∈ xs, -p ≤ x ∧ x ≤ p) :
    -(xs.length * p) ≤ xs.sum ∧ xs.sum ≤ xs.length * p := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    have hx := h x (by simp)
    have tail := ih (fun y hy => h y (by simp [hy]))
    simp only [List.sum_cons, List.length_cons, Int.natCast_add, Int.natCast_one,
      Int.add_mul, Int.one_mul]
    omega

#print axioms offset
#print axioms row_order
#print axioms prefix_bound
end TesseraArrays

import Std

namespace Indexed

def total (xs : List Int) (f : Int → Int) : Int :=
  (xs.map f).sum

def pairs (xs : List Int) (f : Int → Int → Int) : Int :=
  total xs fun x => total xs (f x)

theorem totalAdd (xs : List Int) (f g : Int → Int) :
    total xs (fun x => f x + g x) = total xs f + total xs g := by
  induction xs with
  | nil => simp [total]
  | cons x xs ih => simp [total] at *; grind

theorem scale (xs : List Int) (c : Int) (f : Int → Int) :
    total xs (fun x => c * f x) = c * total xs f := by
  induction xs with
  | nil => simp [total]
  | cons x xs ih => simp [total] at *; grind

theorem pairsAdd (xs : List Int) (f g : Int → Int → Int) :
    pairs xs (fun x y => f x y + g x y) = pairs xs f + pairs xs g := by
  simp only [pairs, totalAdd]

theorem separate (xs : List Int) (c : Int) (f g : Int → Int) :
    pairs xs (fun x y => c * f x * g y) = c * total xs f * total xs g := by
  unfold pairs
  have h : (fun x => total xs (fun y => c * f x * g y)) =
      (fun x => (c * total xs g) * f x) := by
    funext x
    rw [scale]
    grind
  rw [h, scale]
  grind

-- If the supplied envelope covers every intermediate, the symmetric
-- guard is sufficient. Establishing coverage is a separate obligation.
theorem fitsSigned (value bound : Int)
    (lo : -bound ≤ value) (hi : value ≤ bound)
    (guard : bound ≤ 9223372036854775807) :
    -9223372036854775808 ≤ value ∧ value ≤ 9223372036854775807 := by
  omega

-- The source term expressions have separate overflow obligations. Here
-- the terms are their exact values, in the original traversal order.
def Fits (x : Int) : Prop := -9223372036854775808 ≤ x ∧ x ≤ 9223372036854775807

def checkedSum : Int → List Int → Option Int
  | a, [] => some a
  | a, x::xs => if -9223372036854775808 ≤ a+x ∧ a+x ≤ 9223372036854775807
                then checkedSum (a+x) xs else none

theorem checkedPrefixes (xs : List Int) (a : Int)
    (h : ∀ p q : List Int, xs = p ++ q → Fits (a + p.sum)) :
    checkedSum a xs = some (a + xs.sum) := by
  induction xs generalizing a with
  | nil => simp [checkedSum]
  | cons x xs ih =>
    have step := h [x] xs rfl
    simp [Fits] at step
    rw [checkedSum, ite_eq_left step, ih]
    · simp [Int.add_assoc]
    · intro p q hp
      simpa [Int.add_assoc] using h (x::p) q (by simp [hp])

def mass (xs : List Int) : Int := (xs.map fun x => (x.natAbs : Int)).sum

theorem massBounds (xs : List Int) : -mass xs ≤ xs.sum ∧ xs.sum ≤ mass xs := by
  induction xs with
  | nil => simp [mass]
  | cons x xs ih =>
    simp only [mass,List.map_cons,List.sum_cons] at *
    omega

-- Division by two in Rust truncates towards zero. Odd envelopes can be
-- rounded inward by one before testing the two integer endpoints.
theorem signedPrefixes (xs : List Int) (bound : Int)
    (covers : mass xs ≤ bound)
    (low : -18446744073709551616 - 1 ≤ xs.sum - bound)
    (high : xs.sum + bound ≤ 18446744073709551614 + 1) :
    checkedSum 0 xs = some xs.sum := by
  suffices ∀ p q : List Int, xs = p ++ q → Fits (0 + p.sum) by
    simpa using checkedPrefixes xs 0 this
  intro p q split
  subst xs
  have eq : mass (p ++ q) = mass p + mass q := by simp [mass]
  rw [eq] at covers
  rw [List.sum_append] at low high
  have hp := massBounds p
  have hq := massBounds q
  unfold Fits
  omega

theorem monotonePrefixes (xs : List Int)
    (sign : (∀ x ∈ xs, 0 ≤ x) ∨ (∀ x ∈ xs, x ≤ 0)) (fits : Fits xs.sum) :
    checkedSum 0 xs = some xs.sum := by
  have same : mass xs = xs.sum ∨ mass xs = -xs.sum := by
    have pos (ys : List Int) (h : ∀ y ∈ ys, 0 ≤ y) : mass ys = ys.sum := by
      induction ys with
      | nil => rfl
      | cons y ys ih =>
        simp at h
        specialize ih h.2
        simp only [mass,List.map_cons,List.sum_cons] at *
        omega
    have neg (ys : List Int) (h : ∀ y ∈ ys, y ≤ 0) : mass ys = -ys.sum := by
      induction ys with
      | nil => simp [mass]
      | cons y ys ih =>
        simp at h
        specialize ih h.2
        simp only [mass,List.map_cons,List.sum_cons] at *
        omega
    exact sign.imp (pos xs) (neg xs)
  unfold Fits at fits
  apply signedPrefixes xs (mass xs) <;> omega

theorem uniformPrefixes (xs : List Int) (lo hi : Int)
    (terms : ∀ x ∈ xs, lo ≤ x ∧ x ≤ hi)
    (l : -9223372036854775808 ≤ min lo 0 * xs.length)
    (h : max hi 0 * xs.length ≤ 9223372036854775807) :
    checkedSum 0 xs = some xs.sum := by
  suffices ∀ p q : List Int, xs = p ++ q → Fits (0 + p.sum) by
    simpa using checkedPrefixes xs 0 this
  intro p q split
  subst xs
  have bounds : min lo 0 * ((p ++ q).length : Int) ≤ p.sum ∧
      p.sum ≤ max hi 0 * ((p ++ q).length : Int) := by
    clear l h
    induction p with
    | nil =>
      simp only [List.nil_append,List.sum_nil]
      constructor
      · exact Int.mul_nonpos_of_nonpos_of_nonneg (by omega) (by omega)
      · exact Int.mul_nonneg (by omega) (by omega)
    | cons x p ih =>
      rw [List.cons_append] at terms ⊢
      have hx := terms x (by simp)
      specialize ih (fun y hy => terms y (by simp [hy]))
      simp only [List.length_cons,Int.natCast_add,Int.natCast_one,Int.mul_add,Int.mul_one,List.sum_cons]
      omega
  unfold Fits
  omega

-- One scaled column of a partial row. Signed coefficients may reverse
-- the order of its endpoints.
theorem scaledColumn (a l h p : Int) (lo : l ≤ p) (hi : p ≤ h) :
    min (a*l) (a*h) ≤ a*p ∧ a*p ≤ max (a*l) (a*h) := by
  by_cases s : 0 ≤ a
  · have := Int.mul_le_mul_of_nonneg_left lo s
    have := Int.mul_le_mul_of_nonneg_left hi s
    omega
  · have := Int.mul_le_mul_of_nonpos_left (show a ≤ 0 by omega) lo
    have := Int.mul_le_mul_of_nonpos_left (show a ≤ 0 by omega) hi
    omega

def RowsFit (a : Int) : List (List Int) → Prop
  | [] => True
  | row::rs => (∀ p q : List Int, row = p ++ q → Fits (a + p.sum)) ∧
      RowsFit (a + row.sum) rs
termination_by rs => rs.length

theorem appendChecked (p q : List Int) (a b : Int) (h : checkedSum a p = some b) :
    checkedSum a (p ++ q) = checkedSum b q := by
  induction p generalizing a with
  | nil => simp [checkedSum] at h; simp [h]
  | cons x p ih =>
    rw [checkedSum] at h
    rw [List.cons_append,checkedSum]
    split at h <;> simp_all

theorem checkedRows (rows : List (List Int)) (a : Int) (h : RowsFit a rows) :
    checkedSum a rows.flatten = some (a + rows.flatten.sum) := by
  induction rows generalizing a with
  | nil => simp [checkedSum]
  | cons row rs ih =>
    rw [RowsFit] at h
    rw [List.flatten_cons,appendChecked _ _ _ _ (checkedPrefixes row a h.1),
        ih _ h.2,List.sum_append,Int.add_assoc]

inductive PrefixEvidence (xs : List Int) : Prop where
  | rows (blocks : List (List Int)) (eq : xs = blocks.flatten) (h : RowsFit 0 blocks)
  | uniform (lo hi : Int) (terms : ∀ x ∈ xs, lo ≤ x ∧ x ≤ hi)
      (l : -9223372036854775808 ≤ min lo 0 * xs.length)
      (h : max hi 0 * xs.length ≤ 9223372036854775807)
  | monotone (sign : (∀ x ∈ xs, 0 ≤ x) ∨ (∀ x ∈ xs, x ≤ 0)) (fits : Fits xs.sum)
  | signed (bound : Int) (covers : mass xs ≤ bound)
      (low : -18446744073709551616 - 1 ≤ xs.sum - bound)
      (high : xs.sum + bound ≤ 18446744073709551614 + 1)

theorem safeSum {xs : List Int} (e : PrefixEvidence xs) :
    checkedSum 0 xs = some xs.sum := by
  cases e with
  | rows blocks eq h => rw [eq]; simpa using checkedRows blocks 0 h
  | uniform lo hi t l h => exact uniformPrefixes xs lo hi t l h
  | monotone s f => exact monotonePrefixes xs s f
  | signed b c l h => exact signedPrefixes xs b c l h

def orderedPairs (xs : List Int) (f : Int → Int → Int) :=
  xs.flatMap fun x => xs.map (f x)

theorem orderedTotal (xs : List Int) (f : Int → Int → Int) :
    (orderedPairs xs f).sum = pairs xs f := by
  suffices ∀ ys : List Int, (ys.flatMap fun x => xs.map (f x)).sum =
      total ys (fun x => total xs (f x)) from this xs
  intro ys
  induction ys with
  | nil => simp [total]
  | cons y ys ih => simp [total] at *; exact ih

-- Parsing, Rust interval propagation, the computed mass envelope, and
-- the native backend remain outside the model.
end Indexed

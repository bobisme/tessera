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

-- This is an exact Int model. No theorem here certifies parsing, the
-- magnitude test, checked i64 replay, native code, or a Rust execution.
end Indexed

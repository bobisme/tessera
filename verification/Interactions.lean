-- Appended to Gaps.lean by the interaction exporter.
namespace Gaps

-- The interaction is measured in the empty background. No restriction on
-- the values or the number of times a value may occur.
structure Stable (f : List Int → Int) : Prop where
  empty : f [] = 0
  single : ∀ x, f [x] = 0
  mixed : ∀ x y xs, f (x::y::xs) - f (y::xs) - f (x::xs) + f xs =
    f [x,y] - f [y] - f [x] + f []

-- A third-order cost can evade every two-element test.
def triple (xs : List Int) : Int := if xs.length = 3 then 1 else 0

theorem invisible : (∀ x y, triple [x,y] = 0) ∧ ¬ Stable triple := by
  constructor
  · intros; rfl
  · intro h
    have e := h.mixed 0 0 [0]
    simp [triple] at e

theorem marginal {f} (h : Stable f) (x : Int) (xs : List Int) :
    f (x::xs) - f xs = (xs.map fun y => f [x,y]).sum := by
  induction xs with
  | nil => simp [h.empty, h.single]
  | cons y ys ih =>
    have e := h.mixed x y ys
    rw [h.empty, h.single, h.single] at e
    rw [List.map_cons, List.sum_cons]
    omega

def pairs (k : Int → Int → Int) : List Int → Int
  | [] => 0
  | x::xs => (xs.map (k x)).sum + pairs k xs

theorem decompose {f} (h : Stable f) (xs : List Int) :
    f xs = pairs (fun x y => f [x,y]) xs := by
  induction xs with
  | nil => exact h.empty
  | cons x xs ih =>
    rw [pairs, ← ih]
    have := marginal h x xs
    omega

def half (xs : List Int) (x : Int) (c : Int → Int) :=
  (xs.map fun y => c (x-y)).sum

theorem sides {f} (h : Stable f) (c : Int → Int)
    (pair : ∀ x y, f [x,y] = c (x-y) + c (y-x)) (xs : List Int) (x : Int) :
    f (x::xs) - f xs = half xs x c + half (xs.map Int.neg) (-x) c := by
  rw [marginal h]
  simp only [pair, mapPlus, half, List.map_map, Function.comp_def]
  congr 1
  congr 1
  congr 1
  funext y
  change c (y-x) = c (-x - -y)
  congr 1
  omega

theorem halfCut {xs ys : List Int} (p : xs.Perm ys) (cuts : Cuts ys) (x t : Int) :
    half xs x (fun d => max (d-t) 0) =
    (x-t) * ((cuts.left t x).length : Int) - (cuts.left t x).sum := by
  have e := prefixRow _ _ _ (cuts.lo t x) (cuts.hi t x)
  rw [← cuts.split t x] at e
  rw [← e]
  unfold half row
  rw [permMap p]
  congr 1
  congr 1
  funext y
  change max (x-y-t) 0 = _
  omega

theorem halfPlus (xs : List Int) (x : Int) (f g : Int → Int) :
    half xs x (fun d => f d + g d) = half xs x f + half xs x g := by
  simp only [half, mapPlus]

theorem halfTimes (xs : List Int) (x a : Int) (f : Int → Int) :
    half xs x (fun d => a * f d) = a * half xs x f := by
  simp only [half, mapTimes]

theorem asScore {f} (h : Stable f) (c : Int → Int) (zero : c 0 = 0)
    (pair : ∀ x y, f [x,y] = c (x-y) + c (y-x)) (xs : List Int) :
    f xs = score xs c := by
  induction xs with
  | nil => exact h.empty
  | cons x xs ih =>
    have e := marginal h x xs
    simp only [pair, mapPlus] at e
    unfold score at *
    simp only [List.map_cons, List.sum_cons, Int.sub_self, zero, mapPlus]
    omega
end Gaps

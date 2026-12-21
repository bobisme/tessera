-- Appended to Gaps.lean and Interactions.lean by the prefix exporter.
-- One theorem covers every piecewise separable cost. An instance only
-- has to prove that its cost equals `value` at each pair.
namespace Prefixes

abbrev Terms := List ((Int → Int) × (Int → Int))

def terms (ts : Terms) (x y : Int) : Int := (ts.map fun t => t.1 x * t.2 y).sum

-- The first cut above y selects the terms. Cuts need not be ordered.
def value : List ((Int → Int) × Terms) → Terms → Int → Int → Int
  | [], last, x, y => terms last x y
  | (c, ts) :: ps, last, x, y => if y < c x then terms ts x y else value ps last x y

def stat (ys : List Int) (h : Int → Int) (n : Nat) : Int := ((ys.take n).map h).sum

def block (ys : List Int) (ts : Terms) (x : Int) (n m : Nat) : Int :=
  (ts.map fun t => t.1 x * (stat ys t.2 m - stat ys t.2 n)).sum

def fast (ys : List Int) : List ((Int → Int) × Terms) → Terms → Int → Nat → Int
  | [], last, x, n => block ys last x n (max n ys.length)
  | (c, ts) :: ps, last, x, n =>
    let m := max n (ys.countP fun y => decide (y < c x))
    block ys ts x n m + fast ys ps last x m

theorem mapAdd (l : List Int) (f g : Int → Int) :
    (l.map fun y => f y + g y).sum = (l.map f).sum + (l.map g).sum := Gaps.mapPlus l f g

theorem termSum (l : List Int) (ts : Terms) (x : Int) :
    (l.map (terms ts x)).sum = (ts.map fun t => t.1 x * (l.map t.2).sum).sum := by
  induction ts with
  | nil => induction l <;> simp_all [terms]
  | cons t ts ih =>
    have e : terms (t :: ts) x = fun y => t.1 x * t.2 y + terms ts x y := by
      funext y; simp [terms]
    rw [e, mapAdd, Gaps.mapTimes, ih]
    simp

theorem split (ys : List Int) {n m : Nat} (h : n ≤ m) :
    ys.drop n = (ys.drop n).take (m - n) ++ ys.drop m := by
  have e := (List.take_append_drop (m - n) (ys.drop n)).symm
  rw [List.drop_drop] at e
  rwa [show n + (m - n) = m by omega] at e

theorem statSplit (ys : List Int) (h : Int → Int) {n m : Nat} (le : n ≤ m) :
    (((ys.drop n).take (m - n)).map h).sum = stat ys h m - stat ys h n := by
  have e : ys.take m = ys.take n ++ (ys.drop n).take (m - n) := by
    have := @List.take_add _ ys n (m - n)
    rwa [show n + (m - n) = m by omega] at this
  unfold stat
  rw [e, List.map_append, List.sum_append]
  omega

theorem blockSum (ys : List Int) (ts : Terms) (x : Int) {n m : Nat} (le : n ≤ m) :
    (((ys.drop n).take (m - n)).map (terms ts x)).sum = block ys ts x n m := by
  rw [termSum]
  unfold block
  congr 1
  apply List.map_congr_left
  intro t _
  rw [statSplit ys t.2 le]

-- Sorting makes the count of small values the position of the cut.
theorem cutAt (ys : List Int) (sorted : ys.Pairwise (· ≤ ·)) (c : Int) :
    (∀ y ∈ ys.take (ys.countP fun y => decide (y < c)), y < c) ∧
    (∀ y ∈ ys.drop (ys.countP fun y => decide (y < c)), c ≤ y) := by
  induction ys with
  | nil => simp
  | cons a l ih =>
    rw [List.pairwise_cons] at sorted
    have i := ih sorted.2
    by_cases h : a < c
    · rw [List.countP_cons_of_pos (by simpa using h)]
      simp only [List.take_succ_cons, List.drop_succ_cons, List.mem_cons]
      exact ⟨fun y hy => hy.elim (fun e => e ▸ h) (i.1 y), i.2⟩
    · have z : ((a :: l).countP fun y => decide (y < c)) = 0 := by
        rw [List.countP_eq_zero]
        intro y hy
        simp only [List.mem_cons] at hy
        have : a ≤ y := hy.elim (fun e => by omega) (sorted.1 y)
        simp; omega
      rw [z]
      simp only [List.take_zero, List.drop_zero, List.mem_cons]
      refine ⟨by simp, fun y hy => ?_⟩
      have : a ≤ y := hy.elim (fun e => by omega) (sorted.1 y)
      omega

theorem fastSum (ys : List Int) (sorted : ys.Pairwise (· ≤ ·))
    (ps : List ((Int → Int) × Terms)) (last : Terms) (x : Int) (n : Nat) :
    ((ys.drop n).map (value ps last x)).sum = fast ys ps last x n := by
  induction ps generalizing n with
  | nil =>
    have e := split ys (Nat.le_max_left n ys.length)
    rw [List.drop_of_length_le (Nat.le_max_right n ys.length), List.append_nil] at e
    have v : value [] last x = terms last x := rfl
    rw [e, v, blockSum ys last x (Nat.le_max_left _ _)]
    rfl
  | cons p ps ih =>
    obtain ⟨c, ts⟩ := p
    have cut := cutAt ys sorted (c x)
    simp only [fast]
    generalize ys.countP (fun y => decide (y < c x)) = k at cut
    have le : n ≤ max n k := Nat.le_max_left _ _
    rw [← ih, ← blockSum ys ts x le]
    conv => lhs; rw [split ys le]
    rw [List.map_append, List.sum_append]
    congr 1
    · congr 1
      apply List.map_congr_left
      intro y hy
      have small : y < c x := by
        by_cases h : k ≤ n
        · rw [Nat.max_eq_left h] at hy; simp at hy
        · rw [Nat.max_eq_right (by omega)] at hy
          rw [List.take_drop, show n + (k - n) = k by omega] at hy
          exact cut.1 y (List.mem_of_mem_drop hy)
      simp [value, small]
    · congr 1
      apply List.map_congr_left
      intro y hy
      have big : c x ≤ y := by
        apply cut.2
        have : max n k = k + (max n k - k) := by omega
        rw [this, ← List.drop_drop] at hy
        exact List.mem_of_mem_drop hy
      have : ¬ y < c x := by omega
      simp [value, this]

def sort (xs : List Int) : List Int := xs.mergeSort fun a b => decide (a ≤ b)

theorem sortSorted (xs : List Int) : (sort xs).Pairwise (· ≤ ·) := by
  have h := List.pairwise_mergeSort (le := fun a b : Int => decide (a ≤ b))
    (by intro a b c; simp; omega) (by intro a b; simp; omega) xs
  exact h.imp (by simp)

-- No assumption about sorting or cut positions remains.
theorem row (cost : Int → Int → Int) (ps : List ((Int → Int) × Terms)) (last : Terms)
    (same : ∀ x y, cost x y = value ps last x y) (xs : List Int) (x : Int) :
    (xs.map (cost x)).sum = fast (sort xs) ps last x 0 := by
  rw [← fastSum _ (sortSorted xs), List.drop_zero,
    Gaps.permMap (List.mergeSort_perm xs _).symm]
  congr 1
  apply List.map_congr_left
  intro y _
  exact same x y

theorem contribution {f : List Int → Int} (h : Gaps.Stable f)
    (cost : Int → Int → Int) (pair : ∀ x y, f [x,y] = cost x y)
    (ps : List ((Int → Int) × Terms)) (last : Terms)
    (same : ∀ x y, cost x y = value ps last x y) (xs : List Int) (x : Int) :
    f (x::xs) - f xs = fast (sort xs) ps last x 0 := by
  rw [Gaps.marginal h, ← row cost ps last same]
  congr 1
  apply List.map_congr_left
  intro y _
  exact pair x y

end Prefixes

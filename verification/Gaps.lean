import Std

namespace Gaps

def row (xs : List Int) (cut : Int) : Int :=
  (xs.map fun y => max (cut-y) 0).sum

-- At each sweep position the sorted list splits at the strict cut.
theorem prefixRow (left right : List Int) (cut : Int)
    (lo : ∀ y ∈ left, y < cut) (hi : ∀ y ∈ right, cut ≤ y) :
    row (left ++ right) cut = cut * (left.length : Int) - left.sum := by
  induction left with
  | nil =>
    simp only [List.nil_append, List.length_nil, Int.natCast_zero, Int.mul_zero,
      List.sum_nil, Int.sub_zero]
    induction right with
    | nil => rfl
    | cons y ys ih =>
      have h := hi y (by simp)
      have t := ih (by intro z hz; exact hi z (by simp [hz]))
      unfold row at *
      rw [List.map_cons, List.sum_cons, t]
      omega
  | cons y ys ih =>
    have h := lo y (by simp)
    have t := ih (by intro z hz; exact lo z (by simp [hz]))
    simp only [List.cons_append, List.length_cons, List.sum_cons, Int.natCast_add,
      Int.natCast_one, Int.mul_add, Int.mul_one]
    unfold row at *
    rw [List.map_cons, List.sum_cons, t]
    omega

def score (xs : List Int) (cost : Int → Int) : Int :=
  (xs.map fun x => (xs.map fun y => cost (x-y)).sum).sum

theorem permMap {xs ys : List Int} (p : xs.Perm ys) (f : Int → Int) :
    (xs.map f).sum = (ys.map f).sum := by
    induction p with
    | nil => rfl
    | cons x _ ih => simp [ih]
    | swap => simp; omega
    | trans _ _ a b => exact a.trans b

theorem permScore {xs ys : List Int} (p : xs.Perm ys) (cost : Int → Int) :
    score xs cost = score ys cost := by
  unfold score
  rw [permMap p]
  congr 1
  congr 1
  funext x
  exact permMap p _

def sweep (ys : List Int) (t : Int) (left : Int → List Int) : Int :=
  (ys.map fun x => (x-t) * ((left x).length : Int) - (left x).sum).sum

theorem hinge {xs ys : List Int} (p : xs.Perm ys) (t : Int)
    (left right : Int → List Int)
    (split : ∀ x, ys = left x ++ right x)
    (lo : ∀ x y, y ∈ left x → y < x-t)
    (hi : ∀ x y, y ∈ right x → x-t ≤ y) :
    score xs (fun d => max (d-t) 0) = sweep ys t left := by
  rw [permScore p]
  unfold score sweep
  congr 1
  congr 1
  funext x
  have h := prefixRow (left x) (right x) (x-t) (lo x) (hi x)
  rw [← split x] at h
  rw [← h]
  unfold row
  congr 1
  congr 1
  funext y
  change max (x-y-t) 0 = _
  omega

-- A positive-part cost counts each unordered gap in just one direction.
theorem orient (x y t : Int) (ht : 0 ≤ t) :
    max (x-y-t) 0 + max (y-x-t) 0 = max (max (x-y) (y-x) - t) 0 := by
  omega

#print axioms hinge

theorem mapPlus (xs : List Int) (f g : Int → Int) :
    (xs.map fun x => f x + g x).sum = (xs.map f).sum + (xs.map g).sum := by
  induction xs with
  | nil => rfl
  | cons _ _ ih => simp only [List.map_cons, List.sum_cons, ih]; omega

theorem mapTimes (xs : List Int) (a : Int) (f : Int → Int) :
    (xs.map fun x => a * f x).sum = a * (xs.map f).sum := by
  induction xs with
  | nil => simp
  | cons _ _ ih => simp only [List.map_cons, List.sum_cons, ih, Int.mul_add]

theorem scorePlus (xs : List Int) (f g : Int → Int) :
    score xs (fun d => f d + g d) = score xs f + score xs g := by
  simp only [score, mapPlus]

theorem scoreTimes (xs : List Int) (a : Int) (f : Int → Int) :
    score xs (fun d => a * f d) = a * score xs f := by
  simp only [score, mapTimes]

structure Cuts (ys : List Int) where
  left : Int → Int → List Int
  right : Int → Int → List Int
  split : ∀ t x, ys = left t x ++ right t x
  lo : ∀ t x y, y ∈ left t x → y < x-t
  hi : ∀ t x y, y ∈ right t x → x-t ≤ y

theorem useCut {xs ys : List Int} (p : xs.Perm ys) (cuts : Cuts ys) (t : Int) :
    score xs (fun d => max (d-t) 0) = sweep ys t (cuts.left t) :=
  hinge p t _ _ (cuts.split t) (cuts.lo t) (cuts.hi t)

theorem zeroScore (xs : List Int) : score xs (fun _ => 0) = 0 := by
  have h (l : List Int) : (l.map fun _ => (0:Int)).sum = 0 := by
    induction l <;> simp_all
  simp only [score,h]
end Gaps

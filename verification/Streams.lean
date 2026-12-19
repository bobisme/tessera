import Std

namespace Streams

-- A width-w sum at offset i, defined on an arbitrary sequence. The
-- length lemmas restrict its use to the complete windows of a finite input.
def box (x : Nat → Int) (i : Nat) : Nat → Int
  | 0 => 0
  | k+1 => box x i k + x (i+k)

def diff (x : Nat → Int) (d i : Nat) := x (i+d) - x i

theorem one (x : Nat → Int) (i : Nat) : box x i 1 = x i := by simp [box]

theorem slide (x : Nat → Int) (i w : Nat) :
    box x (i+1) w = box x i w - x i + x (i+w) := by
  induction w with
  | zero => simp [box]; omega
  | succ w ih =>
    simp only [box, ih]
    rw [show i+1+w = i+(w+1) by omega]
    omega

def rolling (x : Nat → Int) (w : Nat) : Nat → Int
  | 0 => box x 0 w
  | i+1 => rolling x w i - x i + x (i+w)

def windows (x : Nat → Int) (w i : Nat) := box x i w

theorem rolling_eq (x : Nat → Int) (w : Nat) : rolling x w = windows x w := by
  funext i
  induction i with
  | zero => rfl
  | succ i ih => rw [rolling,ih,windows,windows,slide]

theorem commute (x : Nat → Int) (d w i : Nat) :
    box (diff x d) i w = box x (i+d) w - box x i w := by
  induction w with
  | zero => simp [box]
  | succ w ih =>
    simp only [box, ih]
    unfold diff
    rw [show i+w+d = i+d+w by omega]
    omega

theorem segment (x : Nat → Int) (i a b : Nat) :
    box x i (a+b) = box x i a + box x (i+a) b := by
  induction b with
  | zero => simp [box]
  | succ b ih =>
    rw [← Nat.add_assoc]
    simp only [box, ih]
    simp [Nat.add_assoc, Int.add_assoc]

theorem exchange (x : Nat → Int) (d w i : Nat) :
    box x (i+d) w - box x i w = box (diff x w) i d := by
  rw [commute]
  have h := segment x i d w
  rw [Nat.add_comm d w, segment] at h
  omega

theorem lengths (n w d : Nat) (hw : 0 < w) (hd : 0 < d) :
    n - (w-1) - d = n - d - (w-1) ∧
    n - (w-1) - d = n - w - (d-1) := by omega

theorem replace (left right : List Int) (old new : Int) (f : Int → Int) :
    ((left ++ new :: right).map f).sum =
      ((left ++ old :: right).map f).sum - f old + f new := by
  simp
  omega

-- The indicator of positive keys allows a masked sum to omit filtering.
theorem masked (xs : List Int) (f : Int → Int) (h : f 0 = 0) :
    ((xs.filter (fun x => x > 0)).map f).sum =
      (xs.map (fun x => f (max x 0))).sum := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    by_cases p : x > 0
    · simp [p, show max x 0 = x by omega, ih]
    · simp [p, show max x 0 = 0 by omega, h, ih]

theorem rankedCount (rows ranked : List (Int × Nat)) (p : ranked.Perm rows) :
    (ranked.map Prod.fst).length = rows.length := by
  rw [List.length_map, p.length_eq]

theorem positiveCount (xs : List Int) :
    (xs.filter (fun x => x > 0)).length =
      (xs.map (fun x => if x > 0 then 1 else 0)).sum := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    by_cases p : x > 0 <;> simp [p, ih, Nat.add_comm]

theorem signPositive (x : Int) : (x.sign > 0) ↔ x > 0 := by
  by_cases p : 0 < x
  · rw [Int.sign_eq_one_of_pos p]; omega
  by_cases q : x < 0
  · rw [Int.sign_eq_neg_one_of_neg q]; omega
  rw [show x = 0 by omega]
  decide

end Streams

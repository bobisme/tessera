import Streams

namespace Recurrence
open Streams
abbrev SeqI := Nat → Int
abbrev Kernel := List Int

def dot : Kernel → SeqI → Nat → Int
  | [], _, _ => 0
  | c :: cs, x, i => c * x i + dot cs x (i+1)

def add : Kernel → Kernel → Kernel
  | [], b => b
  | a, [] => a
  | a::as, b::bs => (a+b)::add as bs

theorem dotAdd (a b : Kernel) (x : SeqI) (i : Nat) :
    dot (add a b) x i = dot a x i + dot b x i := by
  induction a generalizing b i with
  | nil => simp [add,dot]
  | cons a as ih =>
    cases b with
    | nil => simp [add,dot]
    | cons b bs => simp only [add,dot,ih]; grind

theorem dotNeg (a : Kernel) (x : SeqI) (i : Nat) :
    dot (a.map (-·)) x i = -dot a x i := by
  induction a generalizing i with
  | nil => simp [dot]
  | cons a as ih => simp only [List.map_cons,dot,ih]; grind

def shift (k : Kernel) (d : Nat) := List.replicate d 0 ++ k

theorem dotShift (k : Kernel) (d : Nat) (x : SeqI) (i : Nat) :
    dot (shift k d) x i = dot k x (i+d) := by
  induction d generalizing i with
  | zero => simp [shift]
  | succ d ih =>
    rw [show shift k (d+1) = 0 :: shift k d by simp [shift,List.replicate_succ]]
    simp [dot,ih,show i+1+d = i+(d+1) by omega]

def window (k : Kernel) : Nat → Kernel
  | 0 => []
  | w+1 => add (window k w) (shift k w)

theorem dotWindow (k : Kernel) (w : Nat) (x : SeqI) (i : Nat) :
    dot (window k w) x i = box (dot k x) i w := by
  induction w with
  | zero => simp [window,dot,box]
  | succ w ih => rw [window,dotAdd,dotShift,ih,box]

theorem windowFun (k : Kernel) (w : Nat) (x : SeqI) :
    dot (window k w) x = fun i => box (dot k x) i w :=
  funext (dotWindow k w x)

theorem identity (x : SeqI) : dot [1] x = x := by
  funext i
  simp [dot]

def lag (k : Kernel) (d : Nat) := add (shift k d) (k.map (-·))

theorem dotLag (k : Kernel) (d : Nat) (x : SeqI) :
    dot (lag k d) x = diff (dot k x) d := by
  funext i
  simp [lag,dotAdd,dotShift,dotNeg,diff,Int.sub_eq_add_neg]

def delta (k : Kernel) : Nat → Kernel
  | 0 => k
  | d+1 => let a := delta k d; add a (shift (a.map (-·)) 1)

def scan (n : Nat) (s : SeqI) (i : Nat) := box s i (n-i)

def recover (n : Nat) : Nat → SeqI → SeqI
  | 0, s => s
  | d+1, s => recover n d (scan n s)

theorem tailZero (k : Kernel) (x : SeqI) (n : Nat) (hx : ∀ j, n ≤ j → x j = 0)
    (i : Nat) (hi : n ≤ i) : dot k x i = 0 := by
  induction k generalizing i with
  | nil => rfl
  | cons a as ih => simp [dot,hx i hi,ih (i+1) (by omega)]

theorem telescope (s : SeqI) (i w : Nat) :
    box (fun j => s j - s (j+1)) i w = s i - s (i+w) := by
  induction w with
  | zero => simp [box]
  | succ w ih => rw [box,ih,← Nat.add_assoc i w 1]; omega

theorem restore (k : Kernel) (d n : Nat) (x : SeqI) (hx : ∀ j, n ≤ j → x j = 0) :
    recover n d (dot (delta k d) x) = dot k x := by
  induction d with
  | zero => rfl
  | succ d ih =>
    rw [recover]
    suffices scan n (dot (delta k (d+1)) x) = dot (delta k d) x by rw [this,ih]
    funext i
    have h : dot (delta k (d+1)) x = fun j =>
        dot (delta k d) x j - dot (delta k d) x (j+1) := by
      funext j
      simp [delta,dotAdd,dotNeg,dotShift,Int.sub_eq_add_neg]
    rw [h,scan,telescope,tailZero _ x n hx (i+(n-i)) (by omega),Int.sub_zero]

def change (x : SeqI) (j : Nat) (v : Int) : SeqI :=
  fun t => if t = j then x t + v else x t

theorem edit (k : Kernel) (x : SeqI) (i j : Nat) (v : Int) :
    dot k (change x j v) i = dot k x i +
      (if i ≤ j then k[j-i]?.getD 0 * v else 0) := by
  induction k generalizing i with
  | nil => simp [dot]
  | cons c cs ih =>
    rw [dot,dot,ih]
    by_cases e : i = j
    · subst j; simp [change]; grind
    by_cases h : i < j
    · simp [change,e,show i ≤ j by omega,show i+1 ≤ j by omega,
          show j-i = j-(i+1)+1 by omega]; grind
    · simp [change,e,show ¬ i ≤ j by omega,show ¬ i+1 ≤ j by omega]

end Recurrence

import Std

/- Run: lean verification/SquareEdits.lean
   The expansion holds for any integer observation of any state, with edits
   applied in list order. Only the implementation of a mixed difference is
   specific to squares. This does not verify Python's enumeration or hashing. -/

namespace SquareEdits

section Expansion
variable {State : Type} (f : State → Int)

def singles (x : State) : List (State → State) → Int
  | [] => 0
  | p :: rest => (f (p x) - f x) + singles x rest

def mixed (x : State) (p : State → State) : List (State → State) → Int
  | [] => 0
  | q :: rest => (f (q (p x)) - f (p x) - f (q x) + f x) + mixed x p rest

def pairs (x : State) : List (State → State) → Int
  | [] => 0
  | p :: rest => mixed f x p rest + pairs (p x) rest

theorem mixed_eq (x : State) (p : State → State) (ps : List (State → State)) :
    mixed f x p ps = singles f (p x) ps - singles f x ps := by
  induction ps with
  | nil => simp [mixed, singles]
  | cons q rest ih => simp only [mixed, singles, ih]; omega

theorem preview (x : State) (ps : List (State → State)) :
    f (ps.foldl (fun y p => p y) x) = f x + singles f x ps + pairs f x ps := by
  induction ps generalizing x with
  | nil => simp [singles, pairs]
  | cons p rest ih =>
    simp only [List.foldl_cons, ih, singles, pairs, mixed_eq]
    omega
end Expansion

def hit (a b c d : Bool) : Int := if a && b && c && d then 1 else 0

theorem oneCorner : ∀ a b c d : Bool,
    hit (!a) b c d - hit a b c d =
      if b && c && d then (if a then -1 else 1) else 0 := by decide

theorem twoCorners : ∀ a b c d : Bool,
    hit (!a) (!b) c d - hit (!a) b c d - hit a (!b) c d + hit a b c d =
      if c && d then (if a == b then 1 else -1) else 0 := by decide

-- A square with side (a,b) and perpendicular (b,-a) has this diagonal.
-- Recover its remaining corners with integer arithmetic at every scale.
theorem recover (r c a b : Int) :
    let s := r + a + b
    let d := c + b - a
    (r + c + s + d) % 2 = 0 ∧
    (r + s + d - c) / 2 = r + b ∧ (c + d + r - s) / 2 = c - a ∧
    (r + s + c - d) / 2 = r + a ∧ (c + d + s - r) / 2 = c + b := by
  dsimp
  omega

end SquareEdits

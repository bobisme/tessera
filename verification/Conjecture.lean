import Finite

namespace Indexed

-- The interaction of two new readings does not depend on the background.
def Pairwise (F : List Int → Int) : Prop :=
  ∀ a b xs, F (a :: b :: xs) - F (a :: xs) - F (b :: xs) + F xs =
    F [a,b] - F [a] - F [b] + F []

theorem pairwisePairs (f : Int → Int → Int) : Pairwise (fun xs => pairs xs f) := by
  intro a b xs
  simp only [pairCons, contribution, totalCons]
  omega

theorem pairwiseUnique (F G : List Int → Int) (hF : Pairwise F) (hG : Pairwise G)
    (empty : F [] = G []) (one : ∀ x, F [x] = G [x])
    (two : ∀ x y, F [x,y] = G [x,y]) (xs : List Int) : F xs = G xs := by
  suffices ∀ a, F (a :: xs) = G (a :: xs) ∧ F xs = G xs from (this 0).2
  induction xs with
  | nil => exact fun a => ⟨one a, empty⟩
  | cons b xs ih =>
    intro a
    have u := hF a b xs
    have v := hG a b xs
    rw [two, one, one, empty, (ih a).1, (ih b).1, (ih b).2] at u
    exact ⟨by omega, (ih b).1⟩

-- A local proof suffices even for asymmetric source terms.
theorem localPairs (f g : Int → Int → Int)
    (h : ∀ x y, f x y + f y x = g x y + g y x) (xs : List Int) :
    pairs xs f = pairs xs g := by
  apply pairwiseUnique (fun l => pairs l f) (fun l => pairs l g)
    (pairwisePairs f) (pairwisePairs g)
  · rfl
  · intro x
    have := h x x
    simp [pairs, total]
    omega
  · intro x y
    have := h x y
    have hx := h x x
    have hy := h y y
    simp [pairs, total]
    omega

end Indexed

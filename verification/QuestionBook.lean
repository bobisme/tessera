import Std

namespace QuestionBook

-- A monotone binary sequence is represented by its number of leading
-- zeroes. A question at index k-1 determines whether that number is < k.
def locate (pivot : Nat → Nat) : Nat → Nat → Nat → Nat
  | 0, _, _ => 0
  | fuel+1, m, cut =>
    if m ≤ 1 then 0
    else
      let k := pivot m
      if cut < k then locate pivot fuel k cut
      else k + locate pivot fuel (m-k) (cut-k)

-- The checker requires each child to fit in the next smaller capacity.
def Checked (pivot : Nat → Nat) (limit : Nat) : Prop :=
  ∀ m, 2 ≤ m → m ≤ limit → 0 < pivot m ∧ pivot m < m ∧
    ∀ fuel : Nat, m ≤ 2^(fuel+1) → pivot m ≤ 2^fuel ∧ m-pivot m ≤ 2^fuel

theorem locate_exact {pivot limit} (ok : Checked pivot limit)
    (fuel m cut : Nat) (small : m ≤ limit) (fits : m ≤ 2^fuel)
    (valid : cut < m) : locate pivot fuel m cut = cut := by
  induction fuel generalizing m cut with
  | zero =>
    simp only [Nat.pow_zero] at fits
    simp only [locate]
    omega
  | succ fuel ih =>
    simp only [locate]
    split
    · omega
    · obtain ⟨_, _, capacity⟩ := ok m (by omega) small
      obtain ⟨left, right⟩ := capacity fuel fits
      split
      · exact ih _ _ (by omega) left (by omega)
      · rw [ih (m-pivot m) (cut-pivot m) (by omega) right (by omega)]
        omega

theorem half_checked (limit : Nat) : Checked (fun m => (m+1)/2) limit := by
  intro m h _
  dsimp only
  refine ⟨by omega, by omega, ?_⟩
  intro fuel bound
  rw [Nat.pow_succ] at bound
  omega

-- Every binary decision tree of this depth has at most this many leaves.
inductive Covers : Nat → Nat → Prop
  | leaf (fuel) : Covers fuel 1
  | branch {fuel a b} : Covers fuel a → Covers fuel b → Covers (fuel+1) (a+b)

theorem capacity {fuel m} (tree : Covers fuel m) : m ≤ 2^fuel := by
  induction tree with
  | leaf => exact Nat.one_le_pow _ _ (by decide)
  | branch _ _ l r =>
    rw [Nat.pow_succ]
    omega

#print axioms locate_exact
#print axioms half_checked
#print axioms capacity
end QuestionBook

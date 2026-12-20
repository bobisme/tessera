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

theorem pad {d n} (tree : Covers d n) (extra : Nat) : Covers (d+extra) n := by
  induction tree with
  | leaf => exact .leaf _
  | branch _ _ l r =>
    rw [Nat.succ_add]
    exact .branch l r

-- Replace every leaf of the first tree by the second decision tree.
theorem independent {d e n m} (left : Covers d n) (right : Covers e m) :
    Covers (d+e) (n*m) := by
  induction left with
  | leaf fuel =>
    rw [Nat.one_mul, Nat.add_comm]
    exact pad right fuel
  | branch _ _ l r =>
    rw [Nat.add_mul, Nat.succ_add]
    exact .branch l r

-- The two outcomes are disjoint. If their combined count exceeds the
-- capacity without the first question, this strategy is optimal.
theorem separator {d e n m} (low : Covers d n) (high : Covers e m)
    (tight : 2^(max d e) < n+m) :
    Covers (max d e + 1) (n+m) ∧
    ∀ k, Covers k (n+m) → max d e + 1 ≤ k := by
  constructor
  · apply Covers.branch
    · simpa [Nat.add_sub_of_le (Nat.le_max_left d e)] using pad low (max d e-d)
    · simpa [Nat.add_sub_of_le (Nat.le_max_right d e)] using pad high (max d e-e)
  · intro k tree
    apply Classical.byContradiction
    intro h
    have bound : 2^k ≤ (2:Nat)^(max d e) := Nat.pow_le_pow_right (by decide) (by omega)
    have := capacity tree
    omega

#print axioms independent
#print axioms separator
#print axioms locate_exact
#print axioms half_checked
#print axioms capacity
end QuestionBook

import Std

/- Run: lean verification/SortLaws.lean
   Which observations does a sorting contract determine, before we pick a plan?
   Rows may carry arbitrary data, including their original positions. -/

namespace SortLaws
variable {Row Value : Type} (key : Row → Int) (see : Row → Value) (xs : List Row)

def Legal (ys : List Row) : Prop :=
  ys.Perm xs ∧ (ys.map key).Pairwise (· ≤ ·)

def Determines : Prop :=
  ∀ ys zs, Legal key xs ys → Legal key xs zs → ys.map see = zs.map see

def AgreesOnTies : Prop :=
  ∀ a ∈ xs, ∀ b ∈ xs, key a = key b → see a = see b

-- Rule out a vacuous proof: at least one result always meets the contract.
theorem realizable : ∃ ys, Legal key xs ys := by
  let le := fun a b => decide (key a ≤ key b)
  have trans : ∀ a b c, le a b → le b c → le a c := by
    simp only [le, decide_eq_true_eq]
    intros
    omega
  have total : ∀ a b, (le a b || le b a) = true := by
    simp only [le, Bool.or_eq_true, decide_eq_true_eq]
    intros
    omega
  refine ⟨xs.mergeSort le, List.mergeSort_perm xs le, List.pairwise_map.mpr ?_⟩
  simpa [le] using List.pairwise_mergeSort trans total xs

-- On (key, observed value) pairs from this input, comparing only the keys
-- is antisymmetric precisely when tied rows agree on the observation.
theorem sufficient (h : AgreesOnTies key see xs) : Determines key see xs := by
  intro ys zs hy hz
  let project := fun a => (key a, see a)
  have eq : ys.map project = zs.map project := by
    apply List.Perm.eq_of_pairwise (le := fun a b => a.1 ≤ b.1)
    · intro a b ha hb ab ba
      obtain ⟨u, hu, rfl⟩ := List.mem_map.mp ha
      obtain ⟨v, hv, rfl⟩ := List.mem_map.mp hb
      have e : key u = key v := Int.le_antisymm ab ba
      exact Prod.ext e (h u (hy.1.subset hu) v (hz.1.subset hv) e)
    · exact List.pairwise_map.mpr (List.pairwise_map.mp hy.2)
    · exact List.pairwise_map.mpr (List.pairwise_map.mp hz.2)
    · exact (hy.1.trans hz.1.symm).map project
  simpa [List.map_map, Function.comp_def, project] using congrArg (List.map Prod.snd) eq

-- Exchange any two equal-key rows, even if other rows lie between them.
private theorem exchange (h : Determines key see xs) (a b : Row) (pre mid post : List Row)
    (eq : key a = key b) (ok : Legal key xs (pre ++ a :: (mid ++ b :: post))) :
    see a = see b := by
  have perm : (pre ++ b :: (mid ++ a :: post)).Perm (pre ++ a :: (mid ++ b :: post)) := by
    apply List.Perm.append_left
    exact (List.Perm.cons b List.perm_middle).trans
      ((List.Perm.swap a b _).trans (List.Perm.cons a List.perm_middle).symm)
  have sorted := ok.2
  have other : Legal key xs (pre ++ b :: (mid ++ a :: post)) := by
    refine ⟨perm.trans ok.1, ?_⟩
    simpa only [List.map_append, List.map_cons, eq] using sorted
  have same := h _ _ ok other
  simp only [List.map_append, List.map_cons, List.append_cancel_left_eq, List.cons.injEq] at same
  exact same.1

theorem determines_iff : Determines key see xs ↔ AgreesOnTies key see xs := by
  refine ⟨?_, sufficient key see xs⟩
  intro h a ha b hb eq
  obtain ⟨ys, ok⟩ := realizable key xs
  have am := ok.1.symm.subset ha
  have bm := ok.1.symm.subset hb
  obtain ⟨pre, tail, rfl⟩ := List.mem_iff_append.mp am
  rcases List.mem_append.mp bm with before | rest
  · obtain ⟨left, mid, rfl⟩ := List.mem_iff_append.mp before
    apply (exchange key see xs h b a left mid tail eq.symm ?_).symm
    simpa only [List.append_assoc, List.cons_append] using ok
  · rcases List.mem_cons.mp rest with rfl | after
    · rfl
    obtain ⟨mid, right, rfl⟩ := List.mem_iff_append.mp after
    exact exchange key see xs h a b pre mid right eq ok

-- A client can replace one plan by another using only their contracts.
theorem replacePlan (reference candidate : List Row → List Row)
    (refOk : ∀ input, Legal key input (reference input))
    (newOk : ∀ input, Legal key input (candidate input))
    (agree : AgreesOnTies key see xs) :
    (candidate xs).map see = (reference xs).map see :=
  sufficient key see xs agree _ _ (newOk xs) (refOk xs)

-- The key projection is always fixed. The position projection is not.
example : Determines key key xs := by
  exact sufficient key key xs (fun _ _ _ _ h => h)

private def rows : List (Int × Nat) := [(2, 0), (2, 1), (1, 2)]

example : ¬ Determines Prod.fst Prod.snd rows := by
  intro det
  have agree := (determines_iff Prod.fst Prod.snd rows).mp det
  have impossible : (0 : Nat) = 1 := agree (2, 0) (by decide) (2, 1) (by decide) rfl
  contradiction

#print axioms realizable
#print axioms determines_iff
#print axioms replacePlan

end SortLaws

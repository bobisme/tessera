import Std

namespace TesseraGPU

-- A reduction round replaces two equal halves by their pairwise sums.
-- This identity applies to exact addition, not arbitrary floating sums.
theorem pair_sum (xs ys : List Int) (h : xs.length = ys.length) :
    (List.zipWith (· + ·) xs ys).sum = xs.sum + ys.sum := by
  induction xs generalizing ys with
  | nil =>
    cases ys <;> simp_all
  | cons x xs ih =>
    cases ys with
    | nil => simp at h
    | cons y ys =>
      simp only [List.length_cons, Nat.succ.injEq] at h
      simp only [List.zipWith_cons_cons, List.sum_cons, ih ys h]
      omega

theorem scratch_bounds (lane delta : Nat) (active : lane < delta)
    (width : delta ≤ 128) : lane + delta < 256 := by omega

theorem output_bounds (i n : Nat) (live : i < n) :
    i / 256 < (n + 255) / 256 := by omega

theorem progress (n : Nat) (more : 1 < n) :
    (n + 255) / 256 < n := by omega

#print axioms pair_sum
#print axioms scratch_bounds
end TesseraGPU

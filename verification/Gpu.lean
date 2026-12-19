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

-- Each broadcast-gradient lane reads one column in flattened row order.
theorem column_bounds (r rows c width : Nat) (hr : r < rows) (hc : c < width) :
    r * width + c < rows * width := by
  calc
    _ < r * width + width := Nat.add_lt_add_left hc _
    _ = (r + 1) * width := (Nat.succ_mul r width).symm
    _ ≤ rows * width := Nat.mul_le_mul_right width hr

-- Local identity for a matrix product term A[i,k] * B[k,j].
-- Pairing the output tangent with its cotangent gives the two
-- transpose-product contributions paired with their input tangents.
theorem product_pullback (a b da db g : Int) :
    g * (da * b + a * db) = da * (g * b) + db * (a * g) := by
  rw [Int.mul_add]
  congr 1 <;> ac_rfl

#print axioms product_pullback

-- A masked row reads only the inclusive prefix, even when future
-- columns differ. Scores and attention-weighted values use this bound.
theorem causal_prefix {α : Type} (row : Nat) (x y : Nat → α)
    (same : ∀ j, j ≤ row → x j = y j) :
    (List.range (row + 1)).map x = (List.range (row + 1)).map y := by
  apply List.map_congr_left
  intro j hj
  exact same j (Nat.le_of_lt_succ (List.mem_range.mp hj))

theorem embedding_bounds (token vocab col width : Nat)
    (valid : token < vocab) (live : col < width) :
    token * width + col < vocab * width :=
  column_bounds token vocab col width valid live
#print axioms pair_sum
#print axioms scratch_bounds
end TesseraGPU

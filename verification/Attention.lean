import Std

namespace TesseraAttention

-- Each stage may fail. The observable outcome is the complete result
-- or failure; this statement does not identify the first failing row.
def rows {α β : Type} (f : α → Option β) : List α → Option (List β)
  | [] => some []
  | x :: xs => do
    let y ← f x
    let ys ← rows f xs
    pure (y :: ys)

theorem fuse {α β γ : Type} (f : α → Option β) (g : β → Option γ) (xs : List α) :
    (rows f xs).bind (rows g) = rows (fun x => (f x).bind g) xs := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    cases h : f x with
    | none => simp [rows, h]
    | some y =>
      cases ht : rows f xs <;> cases hg : g y <;>
        simp [rows, h, ht, hg, ← ih]

theorem attention {Q S W V : Type} (score : Q → Option S)
    (normalize : S → Option W) (weight : W → Option V) (qs : List Q) :
    ((rows score qs).bind (rows normalize)).bind (rows weight) =
      rows (fun q => ((score q).bind normalize).bind weight) qs := by
  rw [fuse, fuse]

#print axioms attention
end TesseraAttention

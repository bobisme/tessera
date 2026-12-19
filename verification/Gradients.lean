import Std

namespace TesseraGradients

-- Exact scalar pairing identities for local reverse rules. These do not
-- assume a differentiation theory for rounded floating-point programs.
theorem product_pairing (x y dx dy seed : Int) :
    seed * (dx * y + x * dy) = (seed * y) * dx + (seed * x) * dy := by
  grind

theorem shared_input (x dx seed : Int) :
    seed * (dx * x + x * dx) = (seed * x + seed * x) * dx := by
  grind

-- The dual of repeating one scalar across a row is summing its adjoints.
theorem broadcast_pairing (dx : Int) (seeds : List Int) :
    (seeds.map (fun g => g * dx)).sum = seeds.sum * dx := by
  induction seeds with
  | nil => simp
  | cons g gs ih => simp [ih, Int.add_mul]

-- A linear map followed by another pulls a seed back in reverse order.
theorem compose {X Y Z : Type} (f : X → Y) (g : Y → Z)
    (gt : Z → Y) (back : Y → X)
    (px : X → X → Int) (py : Y → Y → Int) (pz : Z → Z → Int)
    (hf : ∀ x y, py (f x) y = px x (back y))
    (hg : ∀ y z, pz (g y) z = py y (gt z)) (x : X) (z : Z) :
    pz (g (f x)) z = px x (back (gt z)) := by
  rw [hg, hf]

#print axioms product_pairing
#print axioms shared_input
#print axioms broadcast_pairing
#print axioms compose
end TesseraGradients

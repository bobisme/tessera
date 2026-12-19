import Conjecture

namespace Indexed

structure SpreadSpec (F : List Int → Int) : Prop where
  empty : F [] = 0
  single : ∀ a, F [a] = 0
  shift : ∀ xs c, F (xs.map (· + c)) = F xs
  scale : ∀ xs c, F (xs.map (· * c)) = c*c*F xs
  unit : F [0,1] = 1

theorem twoPoint {F} (h : SpreadSpec F) (x y : Int) : F [x,y] = (y-x)^2 := by
  have s := h.scale [0,1] (y-x)
  have t := h.shift [0,y-x] x
  simp [h.unit] at s t
  rw [t, s]
  grind

-- In particular, this does not assume a polynomial or an upper degree.
theorem spreadUnique {F G} (hf : SpreadSpec F) (hg : SpreadSpec G)
    (pf : Pairwise F) (pg : Pairwise G) (xs : List Int) : F xs = G xs := by
  apply pairwiseUnique F G pf pg
  · rw [hf.empty,hg.empty]
  · intro x; rw [hf.single,hg.single]
  · intro x y; rw [twoPoint hf,twoPoint hg]

def spread (xs : List Int) := pairs xs (fun x y => x*x - x*y)

theorem spreadPairwise : Pairwise spread := pairwisePairs _

theorem doubled (xs : List Int) :
    2 * spread xs = pairs xs (fun x y => (x-y)^2) := by
  unfold spread
  rw [show (2:Int) * pairs xs (fun x y => x*x-x*y) =
    pairs xs (fun x y => (x*x-x*y)+(x*x-x*y)) by rw [pairsAdd]; omega]
  apply localPairs
  intro x y
  grind

theorem mapped (xs : List Int) (g : Int → Int) (f : Int → Int → Int) :
    pairs (xs.map g) f = pairs xs (fun x y => f (g x) (g y)) := by
  simp [pairs,total,List.map_map, Function.comp_def]

theorem spreadSpec : SpreadSpec spread := by
  constructor
  · rfl
  · intro a; simp [spread,pairs,total]
  · intro xs c
    have h := doubled (xs.map (· + c))
    rw [mapped] at h
    rw [show (fun x y : Int => (x+c-(y+c))^2) = (fun x y => (x-y)^2) by
      funext x y; grind] at h
    rw [← doubled] at h
    omega
  · intro xs c
    have h := doubled (xs.map (· * c))
    rw [mapped] at h
    have e : (fun x y : Int => (x*c-y*c)^2) = (fun x y => c*c*((x-y)^2)) := by
      funext x y; grind
    rw [e] at h
    simp only [pairs, scale] at h
    have d := doubled xs
    unfold pairs at d
    rw [← d] at h
    grind
  · rfl

-- A second answer satisfies the original properties but fails Pairwise.
def alternative (xs : List Int) := ((xs.length : Int)-1) * spread xs

theorem alternativeSpec : SpreadSpec alternative := by
  constructor
  · rfl
  · intro a; simp [alternative]
  · intro xs c; simp [alternative,spreadSpec.shift]
  · intro xs c; simp [alternative,spreadSpec.scale]; grind
  · rfl

theorem ambiguous : spread [0,0,1] = 2 ∧ alternative [0,0,1] = 4 := by decide +kernel

theorem zeroConstant {F} (h : SpreadSpec F) (xs : List Int) (c : Int) :
    F (xs.map (fun _ => c)) = 0 := by
  have a := h.scale xs 0
  have b := h.shift (xs.map (· * 0)) c
  simp [List.map_map,Function.comp_def] at a b
  exact b.trans a

theorem permutation {xs ys : List Int} (p : xs.Perm ys) :
    spread xs = spread ys ∧ alternative xs = alternative ys := by
  have h (f : Int → Int) : total xs f = total ys f := by
    induction p with
    | nil => rfl
    | cons x _ ih => rw [totalCons, totalCons, ih]
    | swap x y xs => simp only [totalCons]; omega
    | trans _ _ a b => exact a.trans b
  have s : spread xs = spread ys := by
    unfold spread pairs
    rw [h]
    congr 1
    funext x
    exact h _
  exact ⟨s, by simp [alternative,p.length_eq,s]⟩

end Indexed

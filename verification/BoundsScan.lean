import Std

namespace BoundsScan

structure Band where
  lo : Int
  hi : Int

def Band.has (b : Band) (x : Int) := b.lo ≤ x ∧ x ≤ b.hi

-- Each link gives a permitted increment and the next local interval.
abbrev Links := List (Band × Band)

def fits (p : Band) (x : Int) : Links → List Int → Prop
  | [], [] => p.has x
  | (s,q)::links, y::ys => p.has x ∧ s.has (y-x) ∧ fits q y links ys
  | _, _ => False

def forward (p s q : Band) : Band :=
  ⟨max q.lo (p.lo+s.lo), min q.hi (p.hi+s.hi)⟩

def backward (p s r : Band) : Band :=
  ⟨max p.lo (r.lo-s.hi), min p.hi (r.hi-s.lo)⟩

def scan (p : Band) : Links → Band × List Band
  | [] => (p, [])
  | (s,q)::links =>
    let (r,rs) := scan (forward p s q) links
    (backward p s r, r::rs)

def encloses : List Band → List Int → Prop
  | [], [] => True
  | b::bs, x::xs => b.has x ∧ encloses bs xs
  | _, _ => False

theorem headFits {p x links xs} (h : fits p x links xs) : p.has x := by
  cases links <;> cases xs <;> simp [fits] at h <;> grind

theorem changeHead {p q x links xs} (h : fits p x links xs) (hq : q.has x) :
    fits q x links xs := by
  cases links <;> cases xs <;> simp [fits] at * <;> grind

-- Any witness implies both endpoint vectors are themselves witnesses.
-- The same induction bounds every coordinate of the original witness.
theorem extrema (links : Links) (p : Band) (x : Int) (xs : List Int)
    (h : fits p x links xs) :
    let (r,rs) := scan p links
    fits p r.lo links (rs.map Band.lo) ∧ fits p r.hi links (rs.map Band.hi) ∧
      r.has x ∧ encloses rs xs := by
  induction links generalizing p x xs with
  | nil =>
    cases xs <;> simp [fits,scan,encloses,Band.has] at * <;> omega
  | cons link links ih =>
    obtain ⟨s,q⟩ := link
    cases xs with
    | nil => simp [fits] at h
    | cons y ys =>
      simp only [fits] at h
      have hy := headFits h.2.2
      have hf : (forward p s q).has y := by
        simp only [forward,Band.has] at *
        omega
      have t := ih (forward p s q) y ys (changeHead h.2.2 hf)
      obtain ⟨r,rs,e⟩ : ∃ r rs, scan (forward p s q) links = (r,rs) :=
        ⟨_,_,(Prod.eta _).symm⟩
      simp only [scan,e,List.map_cons,fits,encloses] at t ⊢
      have l := headFits t.1
      have u := headFits t.2.1
      have lt : fits q r.lo links (rs.map Band.lo) :=
        changeHead t.1 (by simp [forward,Band.has] at l ⊢; omega)
      have ut : fits q r.hi links (rs.map Band.hi) :=
        changeHead t.2.1 (by simp [forward,Band.has] at u ⊢; omega)
      refine ⟨⟨?_,?_,lt⟩,⟨?_,?_,ut⟩,?_,t.2.2.1,t.2.2.2⟩
      all_goals
        simp only [forward,backward,Band.has] at *
        omega

-- These are exactly the emptiness checks in the forward pass.
def possible (p : Band) : Links → Prop
  | [] => p.lo ≤ p.hi
  | (s,q)::links => p.lo ≤ p.hi ∧ s.lo ≤ s.hi ∧ possible (forward p s q) links

theorem feasible (links : Links) (p : Band) :
    possible p links ↔ ∃ x xs, fits p x links xs := by
  induction links generalizing p with
  | nil =>
    constructor
    · intro h
      exact ⟨p.lo, [], by simp [fits,Band.has,possible] at *; omega⟩
    · rintro ⟨x,xs,h⟩
      have a := headFits h
      simp only [possible,Band.has] at *
      omega
  | cons link links ih =>
    obtain ⟨s,q⟩ := link
    rw [possible,ih]
    constructor
    · rintro ⟨hp,hs,y,ys,h⟩
      have a := headFits h
      simp only [forward,Band.has] at a
      refine ⟨max p.lo (y-s.hi),y::ys,?_⟩
      rw [fits]
      refine ⟨?_,?_,changeHead h ?_⟩ <;> unfold Band.has <;> omega
    · rintro ⟨x,xs,h⟩
      cases xs with
      | nil => simp [fits] at h
      | cons y ys =>
        rw [fits] at h
        have a := headFits h.2.2
        refine ⟨?_,?_,y,ys,changeHead h.2.2 ?_⟩ <;>
          simp only [forward,Band.has] at * <;> omega

#print axioms feasible
#print axioms extrema
end BoundsScan

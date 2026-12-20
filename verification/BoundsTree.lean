import Std

namespace BoundsTree

structure Band where
  lo : Int
  hi : Int

def Band.has (b : Band) (v : Int) := b.lo ≤ v ∧ v ≤ b.hi

variable {ι : Type}
abbrev Values (ι : Type) := ι → Int
abbrev Result (ι : Type) := Option (Values ι × Values ι)

def Exact (P : Values ι → Prop) : Result ι → Prop
  | none => ∀ x, ¬ P x
  | some (a,b) => P a ∧ P b ∧ ∀ x, P x → ∀ i, a i ≤ x i ∧ x i ≤ b i

-- The base case is any collection of independent nonempty windows.
theorem roots (w : ι → Band) (h : ∀ i, (w i).lo ≤ (w i).hi) :
    Exact (fun x => ∀ i, (w i).has (x i))
      (some (fun i => (w i).lo, fun i => (w i).hi)) := by
  simp only [Exact,Band.has]
  exact ⟨fun i => ⟨by omega,h i⟩, fun i => ⟨h i,by omega⟩, fun _ hx => hx⟩

-- A new leaf is `none`; existing vertices are `some i`. P can encode
-- any remaining forest, with any parent p, including other siblings.
variable (P : Values ι → Prop) (p : ι) (w s : Band)

def attached (x : Values (Option ι)) :=
  P (fun i => x (some i)) ∧ w.has (x none) ∧ s.has (x (some p) - x none)

def narrowed (x : Values ι) :=
  P x ∧ w.lo + s.lo ≤ x p ∧ x p ≤ w.hi + s.hi

def extend (x : Values ι) (y : Int) : Values (Option ι)
  | none => y
  | some i => x i

def restore (r : Result ι) : Result (Option ι) :=
  if w.lo > w.hi ∨ s.lo > s.hi then none else
  r.map fun (a,b) =>
    (extend a (max w.lo (a p - s.hi)), extend b (min w.hi (b p - s.lo)))

theorem project (x : Values (Option ι)) (h : attached P p w s x) :
    narrowed P p w s (fun i => x (some i)) := by
  refine ⟨h.1,?_⟩
  dsimp
  simp only [attached,Band.has] at h
  omega

-- Removing a leaf and restoring it preserves impossibility and both
-- attainable extrema. Iterate once per edge in reverse discovery order.
theorem leaf (r : Result ι) (h : Exact (narrowed P p w s) r) :
    Exact (attached P p w s) (restore p w s r) := by
  unfold restore
  split
  · simp only [Exact,attached,Band.has]
    intro x hx
    omega
  · cases r with
    | none =>
      intro x hx
      exact h _ (project P p w s x hx)
    | some pair =>
      obtain ⟨a,b⟩ := pair
      simp only [Exact] at h
      simp only [Option.map,Exact]
      refine ⟨?_,?_,?_⟩
      · have ha := h.1
        simp only [narrowed] at ha
        simp only [attached,extend,Band.has]
        exact ⟨ha.1,by omega,by omega⟩
      · have hb := h.2.1
        simp only [narrowed] at hb
        simp only [attached,extend,Band.has]
        exact ⟨hb.1,by omega,by omega⟩
      · intro x hx i
        have bounds := h.2.2 _ (project P p w s x hx)
        cases i with
        | some j => exact bounds j
        | none =>
          have parent := bounds p
          simp only [attached, Band.has] at hx
          simp only [extend]
          omega

theorem emptyRoot (w : ι → Band) (i : ι) (h : (w i).hi < (w i).lo) :
    Exact (fun x => ∀ j, (w j).has (x j)) none := by
  intro x hx
  have bad := hx i
  unfold Band.has at bad
  omega

-- A forest starts with independent roots. Each subsequent vertex has
-- exactly one parent among existing vertices. Reversing that construction
-- gives the elimination order without any bound on depth or fan-out.
inductive Forest : Type → Type 1 where
  | roots {α : Type} : Forest α
  | add {α : Type} (rest : Forest α) (parent : α) (step : Band) : Forest (Option α)

def Fits : {α : Type} → Forest α → (α → Band) → Values α → Prop
  | _, .roots, windows, x => ∀ i, (windows i).has (x i)
  | _, .add rest parent step, windows, x =>
    attached (Fits rest (fun i => windows (some i))) parent (windows none) step x

noncomputable def tighten (windows : Option ι → Band) (parent : ι) (step : Band) (i : ι) : Band :=
  open Classical in
  let b := windows (some i)
  if i = parent then
    ⟨max b.lo ((windows none).lo + step.lo), min b.hi ((windows none).hi + step.hi)⟩
  else b

def edges : {α : Type} → Forest α → Values α → Prop
  | _, .roots, _ => True
  | _, .add rest parent step, x =>
    edges rest (fun i => x (some i)) ∧ step.has (x (some parent) - x none)

theorem separate (f : Forest ι) (a : ι → Band) (x : Values ι) :
    Fits f a x ↔ edges f x ∧ ∀ i, (a i).has (x i) := by
  induction f with
  | roots => simp [Fits,edges]
  | add rest parent step ih =>
    simp only [Fits,attached,edges,ih,Option.forall]
    grind

theorem reduce (f : Forest ι) (a : Option ι → Band) :
    Fits f (tighten a p s) = narrowed (Fits f (fun i => a (some i))) p (a none) s := by
  funext x
  apply propext
  simp only [narrowed,separate,Band.has]
  constructor
  · rintro ⟨e,h⟩
    have k := h p
    simp [tighten] at k
    refine ⟨⟨e,?_⟩,by omega,by omega⟩
    intro i
    specialize h i
    by_cases he : i = p <;> simp [tighten,he] at h ⊢ <;> omega
  · rintro ⟨⟨e,h⟩,l,u⟩
    refine ⟨e,?_⟩
    intro i
    specialize h i
    by_cases he : i = p <;> simp [tighten,he] at h ⊢ <;> omega

noncomputable def solve : {α : Type} → Forest α → (α → Band) → Result α
  | _, .roots, a =>
    open Classical in
    if ∀ i, (a i).lo ≤ (a i).hi then some (fun i => (a i).lo, fun i => (a i).hi) else none
  | _, .add rest parent step, a =>
    restore parent (a none) step (solve rest (tighten a parent step))

theorem forestExact (f : Forest ι) (a : ι → Band) : Exact (Fits f a) (solve f a) := by
  induction f with
  | roots =>
    rw [solve]
    split
    · rename_i h
      exact roots a h
    · rename_i h
      obtain ⟨i,hi⟩ := Classical.not_forall.mp h
      exact emptyRoot a i (by omega)
  | add rest parent step ih =>
    rw [solve]
    have h := ih (tighten a parent step)
    rw [reduce] at h
    exact leaf _ parent (a none) step _ h

#print axioms leaf
#print axioms forestExact
end BoundsTree

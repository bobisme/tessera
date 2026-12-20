import Std

namespace BoundsCycle

-- Consider one direction of the bounds (negate values for lower bounds).
-- Subtract a feasible assignment f from every upper bound. An edge
-- x[j] ≤ x[i] + w now costs f[i] + w - f[j], which is nonnegative.
theorem slack (fi fj w u : Int) (h : fj ≤ fi + w) :
    0 ≤ fi + w - fj ∧ (u + w) - fj = (u - fi) + (fi + w - fj) := by omega

structure Graph where
  nodes : List Nat
  chords : List Nat
  initial : Nat → Int
  tree : Nat → Nat → Int → Prop
  extra : Nat → Nat → Nat → Int → Prop
  ends : Nat → Nat → Prop
  treeOK : ∀ i j w, tree i j w → j ∈ nodes ∧ 0 ≤ w
  extraOK : ∀ c i j w, extra c i j w →
    c ∈ chords ∧ j ∈ nodes ∧ 0 ≤ w ∧ ends c i ∧ ends c j ∧ (∀ v, ends c v → v = i ∨ v = j)

variable {g : Graph}

-- A bound produced by any sequence of individual relaxations.
inductive Reach (g : Graph) : Nat → Int → Prop where
  | start (i) : i ∈ g.nodes → Reach g i (g.initial i)
  | tree {i j d w} : Reach g i d → g.tree i j w → Reach g j (d+w)
  | extra {c i j d w} : Reach g i d → g.extra c i j w → Reach g j (d+w)

-- Keep a list of distinct vertices and of the extra links used.
inductive Simple (g : Graph) : Nat → Int → List Nat → List Nat → Prop where
  | start (i) : i ∈ g.nodes → Simple g i (g.initial i) [i] []
  | tree {i j d w vs cs} : Simple g i d vs cs → g.tree i j w → j ∉ vs →
      Simple g j (d+w) (j::vs) cs
  | extra {c i j d w vs cs} : Simple g i d vs cs → g.extra c i j w → j ∉ vs →
      Simple g j (d+w) (j::vs) (c::cs)

theorem truncate {i d vs cs} (p : Simple g i d vs cs) (j : Nat) (h : j ∈ vs) :
    ∃ e us ks, Simple g j e us ks ∧ e ≤ d := by
  induction p with
  | start a ha =>
    simp only [List.mem_singleton] at h
    subst j
    exact ⟨_,_,_,.start a ha,by omega⟩
  | tree p edge fresh ih =>
    rcases List.mem_cons.mp h with rfl | old
    · exact ⟨_,_,_,.tree p edge fresh,by omega⟩
    obtain ⟨e,us,ks,t,le⟩ := ih old
    have nonneg := (g.treeOK _ _ _ edge).2
    exact ⟨e,us,ks,t,by omega⟩
  | extra p edge fresh ih =>
    rcases List.mem_cons.mp h with rfl | old
    · exact ⟨_,_,_,.extra p edge fresh,by omega⟩
    obtain ⟨e,us,ks,t,le⟩ := ih old
    have nonneg := (g.extraOK _ _ _ _ edge).2.2.1
    exact ⟨e,us,ks,t,by omega⟩

theorem simplify {i d} (p : Reach g i d) :
    ∃ e vs cs, Simple g i e vs cs ∧ e ≤ d := by
  induction p with
  | start a ha => exact ⟨_,_,_,.start a ha,by omega⟩
  | @tree i j d w _ edge ih =>
    obtain ⟨e,vs,cs,t,le⟩ := ih
    by_cases old : j ∈ vs
    · obtain ⟨b,us,ks,u,h⟩ := truncate t j old
      have := (g.treeOK _ _ _ edge).2
      exact ⟨_,_,_,u,by omega⟩
    exact ⟨_,_,_,.tree t edge old,by omega⟩
  | @extra c i j d w _ edge ih =>
    obtain ⟨e,vs,cs,t,le⟩ := ih
    by_cases old : j ∈ vs
    · obtain ⟨b,us,ks,u,h⟩ := truncate t j old
      have := (g.extraOK _ _ _ _ edge).2.2.1
      exact ⟨_,_,_,u,by omega⟩
    exact ⟨_,_,_,.extra t edge old,by omega⟩

theorem count {i d vs cs} (p : Simple g i d vs cs) :
    vs.Nodup ∧ vs ⊆ g.nodes ∧ cs.Nodup ∧ cs ⊆ g.chords ∧ cs.length < vs.length ∧
    i ∈ vs ∧ ∀ c ∈ cs, ∀ v, g.ends c v → v ∈ vs := by
  induction p with
  | start a ha => simp [ha]
  | tree _ edge fresh ih =>
    obtain ⟨nv,sv,nc,sc,l,_,ends⟩ := ih
    refine ⟨List.nodup_cons.mpr ⟨fresh,nv⟩,List.cons_subset.mpr ⟨(g.treeOK _ _ _ edge).1,sv⟩,
      nc,sc,by simp; omega,by simp,?_⟩
    exact fun c hc v hv => List.mem_cons_of_mem _ (ends c hc v hv)
  | extra _ edge fresh ih =>
    obtain ⟨nv,sv,nc,sc,l,hi,ends⟩ := ih
    obtain ⟨hc,hj,_,_,atJ,both⟩ := g.extraOK _ _ _ _ edge
    refine ⟨List.nodup_cons.mpr ⟨fresh,nv⟩,List.cons_subset.mpr ⟨hj,sv⟩,
      List.nodup_cons.mpr ⟨fun h => fresh (ends _ h _ atJ),nc⟩,
      List.cons_subset.mpr ⟨hc,sc⟩,by simpa using l,by simp,?_⟩
    intro c h v hv
    rcases List.mem_cons.mp h with rfl | old
    · rcases both v hv with rfl | rfl <;> simp_all
    exact List.mem_cons_of_mem _ (ends c old v hv)

-- At round r the tree pass has completed. The chord inequalities use
-- the previous round; in-place relaxation may improve them further.
structure Sweeps (g : Graph) where
  bound : Nat → Nat → Int
  initial : ∀ r i, bound r i ≤ g.initial i
  tree : ∀ r i j w, g.tree i j w → bound r j ≤ bound r i + w
  extra : ∀ r c i j w, g.extra c i j w → bound (r+1) j ≤ bound r i + w

theorem propagated (s : Sweeps g) {i d vs cs} (p : Simple g i d vs cs)
    (r : Nat) (budget : cs.length ≤ r) : s.bound r i ≤ d := by
  induction p generalizing r with
  | start => exact s.initial _ _
  | tree _ edge _ ih =>
    have := s.tree r _ _ _ edge
    have := ih r budget
    omega
  | extra _ edge _ ih =>
    cases r with
    | zero => simp at budget
    | succ r =>
      have := s.extra r _ _ _ _ edge
      have := ih r (by simpa using budget)
      omega

def limit (g : Graph) := min g.chords.length (g.nodes.length - 1)

theorem stable (s : Sweeps g) {i d} (p : Reach g i d) : s.bound (limit g) i ≤ d := by
  obtain ⟨e,vs,cs,t,le⟩ := simplify p
  obtain ⟨nv,sv,nc,sc,l,_⟩ := count t
  have := nv.length_le_of_subset sv
  have := nc.length_le_of_subset sc
  exact Int.le_trans (propagated s t _ (by unfold limit; omega)) le

theorem noFurtherChange (s : Sweeps g)
    (origin : ∀ i, Reach g i (s.bound (limit g) i))
    {c i j w} (edge : g.extra c i j w) :
    s.bound (limit g) j ≤ s.bound (limit g) i + w :=
  stable s (.extra (origin i) edge)

#print axioms noFurtherChange
end BoundsCycle

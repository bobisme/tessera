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

-- A decision tree may ask only questions available in the current state.
inductive Solves {S : Type} (done : S → Prop) (step : S → S → S → Prop) :
    S → Nat → Prop
  | leaf {s d} : done s → Solves done step s d
  | ask {s a b d} : step s a b → Solves done step a d →
      Solves done step b d → Solves done step s (d+1)

-- A lower bound survives every first question if one answer retains
-- at least the claimed bound minus one.
def Adversary {S : Type} (done : S → Prop) (step : S → S → S → Prop)
    (cost : S → Nat) : Prop :=
  (∀ s, done s → cost s = 0) ∧
  (∀ s a b, step s a b → cost s ≤ max (cost a) (cost b) + 1)

theorem worst_case {S : Type} {done : S → Prop} {step : S → S → S → Prop}
    {cost : S → Nat} (h : Adversary done step cost) {s d}
    (tree : Solves done step s d) : cost s ≤ d := by
  induction tree with
  | leaf solved => rw [h.1 _ solved]; omega
  | ask move _ _ l r =>
    have := h.2 _ _ _ move
    omega

-- Questions in independent factors can be interleaved, but each
-- question changes only one factor's state.
inductive EitherStep {S T : Type} (p : S → S → S → Prop) (q : T → T → T → Prop) :
    S × T → S × T → S × T → Prop
  | left {s a b t} : p s a b → EitherStep p q (s,t) (a,t) (b,t)
  | right {s t a b} : q t a b → EitherStep p q (s,t) (s,a) (s,b)

theorem independent_lower {S T : Type} {p : S → S → S → Prop}
    {q : T → T → T → Prop} {f : S → Prop} {g : T → Prop}
    {u : S → Nat} {v : T → Nat} (l : Adversary f p u) (r : Adversary g q v) :
    Adversary (fun z => f z.1 ∧ g z.2) (EitherStep p q)
      (fun z => u z.1 + v z.2) := by
  constructor
  · intro z h
    change u z.1 + v z.2 = 0
    rw [l.1 _ h.1, r.1 _ h.2]
  · intro z a b move
    cases move with
    | left h => have := l.2 _ _ _ h; dsimp; omega
    | right h => have := r.2 _ _ _ h; dsimp; omega

-- Finish the first component, then run the second interview regardless
-- of which leaf the first reached. Unused fuel at a leaf is harmless.
theorem independent_upper {S T : Type} {p : S → S → S → Prop}
    {q : T → T → T → Prop} {f : S → Prop} {g : T → Prop}
    {s : S} {t : T} {d e : Nat} (l : Solves f p s d) (r : Solves g q t e) :
    Solves (fun z => f z.1 ∧ g z.2) (EitherStep p q) (s,t) (d+e) := by
  induction l with
  | leaf h =>
    induction r with
    | leaf k => exact .leaf ⟨h,k⟩
    | ask move _ _ a b => exact .ask (.right move) a b
  | ask move _ _ a b =>
    rw [Nat.succ_add]
    exact .ask (.left move) a b

theorem independent_exact {S T : Type} {p : S → S → S → Prop}
    {q : T → T → T → Prop} {f : S → Prop} {g : T → Prop}
    {u : S → Nat} {v : T → Nat} (a : Adversary f p u) (b : Adversary g q v)
    {s : S} {t : T} (l : Solves f p s (u s)) (r : Solves g q t (v t)) :
    Solves (fun z => f z.1 ∧ g z.2) (EitherStep p q) (s,t) (u s + v t) ∧
    ∀ d, Solves (fun z => f z.1 ∧ g z.2) (EitherStep p q) (s,t) d →
      u s + v t ≤ d :=
  ⟨independent_upper l r, fun _ tree => worst_case (independent_lower a b) tree⟩

#print axioms independent_exact

-- Depth-bounded identification on a domain of binary schedules.
def restrictBit {α : Type} (p : (α → Bool) → Prop) (i : α) (b : Bool) :=
  fun x => p x ∧ x i = b

inductive Identifies {α : Type} : ((α → Bool) → Prop) → Nat → Prop
  | stop {p d} : (∀ x y, p x → p y → x = y) → Identifies p d
  | ask {p d} (i : α) : Identifies (restrictBit p i false) d →
      Identifies (restrictBit p i true) d → Identifies p (d+1)

-- On a domain where the postponed reading is fixed, simulate a tree
-- for the default value by renaming this one bit.
theorem simulate_bit {α : Type} {p q : (α → Bool) → Prop} {d : Nat}
    (t : Identifies p d) (f : (α → Bool) → (α → Bool))
    (inj : ∀ x y, q x → q y → f x = f y → x = y)
    (maps : ∀ x, q x → p (f x))
    (askable : ∀ i, ∃ (j : α) (g : Bool → Bool), ∀ x, q x → f x i = g (x j)) : Identifies q d := by
  induction t generalizing q with
  | stop h => exact .stop fun x y a b => inj x y a b (h _ _ (maps x a) (maps y b))
  | @ask p d i _ _ l r =>
    obtain ⟨j,g,h⟩ := askable i
    have branch (b : Bool) : Identifies (restrictBit q j b) d := by
      have m : ∀ x, restrictBit q j b x → restrictBit p i (g b) (f x) :=
        fun x a => ⟨maps x a.1, (h x a.1).trans (congrArg g a.2)⟩
      have a : ∀ k, ∃ (u : α) (g : Bool → Bool), ∀ x, restrictBit q j b x → f x k = g (x u) := by
        intro k
        obtain ⟨u,v,w⟩ := askable k
        exact ⟨u,v,fun x hx => w x hx.1⟩
      cases e : g b <;> rw [e] at m
      · exact l (fun x y u v => inj x y u.1 v.1) m a
      · exact r (fun x y u v => inj x y u.1 v.1) m a
    exact .ask j (branch false) (branch true)

-- If each extreme has a safe default, an identifying tree can start
-- inside the order without increasing its worst-case depth.
theorem internal_first {α : Type} [DecidableEq α] {p : (α → Bool) → Prop}
    {d : Nat} (t : Identifies p d) (inside : α → Prop)
    (safe : ∀ i, ¬inside i → ∃ b, ∀ x, p x → p (fun j => if j = i then b else x j))
    (vary : ∃ x y j, p x ∧ p y ∧ inside j ∧ x j ≠ y j) :
    ∃ j k, inside j ∧ d = k+1 ∧ ∀ b, Identifies (restrictBit p j b) k := by
  induction t with
  | stop h =>
    obtain ⟨x,y,j,u,v,_,ne⟩ := vary
    exact False.elim (ne (congrFun (h x y u v) j))
  | @ask p d i low high l r =>
    by_cases hi : inside i
    · exact ⟨i,d,hi,rfl,fun b => by cases b; exact low; exact high⟩
    obtain ⟨b,h⟩ := safe i hi
    let f := fun (x : α → Bool) j => if j = i then b else x j
    have m : ∀ x, p x → restrictBit p i b (f x) :=
      fun x hx => ⟨h x hx, by simp [f]⟩
    have safe' : ∀ j, ¬inside j → ∃ c, ∀ x, restrictBit p i b x →
        restrictBit p i b (fun k => if k = j then c else x k) := by
      intro j hj
      by_cases e : i = j
      · subst j; exact ⟨b,fun x hx => m x hx.1⟩
      obtain ⟨c,hc⟩ := safe j hj
      exact ⟨c,fun x hx => ⟨hc x hx.1, by simp [e,hx.2]⟩⟩
    obtain ⟨x,y,j,u,v,hj,ne⟩ := vary
    have ji : j ≠ i := by grind
    have vary' : ∃ x y j, restrictBit p i b x ∧ restrictBit p i b y ∧ inside j ∧ x j ≠ y j :=
      ⟨f x,f y,j,m x u,m y v,hj,by simpa [f,ji] using ne⟩
    obtain ⟨a,k,ha,dk,sub⟩ : ∃ a k, inside a ∧ d = k+1 ∧
        ∀ c, Identifies (restrictBit (restrictBit p i b) a c) k := by
      cases b
      · exact l safe' vary'
      · exact r safe' vary'
    have ai : a ≠ i := by grind
    refine ⟨a,d,ha,rfl,?_⟩
    intro c
    rw [dk]
    have branch (z : Bool) : Identifies (restrictBit (restrictBit p a c) i z) k := by
      apply simulate_bit (sub c) f
      · intro s t hs ht eq
        funext w
        by_cases e : w = i
        · subst w; exact hs.2.trans ht.2.symm
        · simpa [f,e] using congrFun eq w
      · exact fun s hs => ⟨m s hs.1.1,by simp [f,ai,hs.1.2]⟩
      · exact fun w => ⟨w,fun z => if w = i then b else z,fun _ _ => rfl⟩
    exact .ask i (branch false) (branch true)

def OrderedBits {α : Type} (edge : α → α → Prop) (x : α → Bool) : Prop :=
  ∀ i j, edge i j → x i = true → x j = true

def Internal {α : Type} (edge : α → α → Prop) (j : α) : Prop :=
  (∃ i, edge i j) ∧ (∃ k, edge j k)

theorem ordered_internal_first {α : Type} [DecidableEq α] (edge : α → α → Prop)
    {d : Nat} (t : Identifies (OrderedBits edge) d) (live : ∃ j, Internal edge j) :
    ∃ j k, Internal edge j ∧ d = k+1 ∧
      ∀ b, Identifies (restrictBit (OrderedBits edge) j b) k := by
  apply internal_first t
  · intro i hi
    by_cases h : ∃ j, edge j i
    · have sink : ∀ k, ¬edge i k := fun k e => hi ⟨h,k,e⟩
      refine ⟨true,?_⟩
      intro x hx a b e ha
      have ne : a ≠ i := fun eq => sink b (eq ▸ e)
      simp [ne] at ha
      simp [hx a b e ha]
    · refine ⟨false,?_⟩
      intro x hx a b e ha
      have ne : b ≠ i := fun eq => h ⟨a,eq ▸ e⟩
      by_cases eq : a = i
      · simp [eq] at ha
      · simp [eq] at ha
        simpa [ne] using hx a b e ha
  · obtain ⟨j,h⟩ := live
    exact ⟨fun _ => false,fun _ => true,j,fun _ _ _ v => v,fun _ _ _ _ => rfl,h,by simp⟩

-- Swap two readings with identical incoming and outgoing edges. Their
-- bits can differ, but either first question has the same branch costs.
theorem twin_branch {α : Type} [DecidableEq α] (edge : α → α → Prop)
    (a b : α) (incoming : ∀ i, edge i a ↔ edge i b)
    (outgoing : ∀ j, edge a j ↔ edge b j) (v : Bool) (d : Nat)
    (tree : Identifies (restrictBit (OrderedBits edge) a v) d) :
    Identifies (restrictBit (OrderedBits edge) b v) d := by
  let swap := fun i => if i = a then b else if i = b then a else i
  have inv (i : α) : swap (swap i) = i := by
    unfold swap
    grind
  have left (i j : α) : edge (swap i) j ↔ edge i j := by
    unfold swap
    split
    · subst i; exact (outgoing j).symm
    · split
      · subst i; exact outgoing j
      · rfl
  have right (i j : α) : edge i (swap j) ↔ edge i j := by
    unfold swap
    split
    · subst j; exact (incoming i).symm
    · split
      · subst j; exact incoming i
      · rfl
  apply simulate_bit tree (fun x i => x (swap i))
  · intro x y _ _ h
    funext i
    simpa [inv] using congrFun h (swap i)
  · intro x hx
    constructor
    · intro i j e
      exact hx.1 _ _ ((left i (swap j)).mpr ((right i j).mpr e))
    · simpa [swap] using hx.2
  · exact fun i => ⟨swap i,id,fun _ _ => rfl⟩

-- The residual induced order excludes all predecessors on low or
-- all successors on high. No twin can remain an internal pivot.
theorem twin_extreme {α : Type} (edge : α → α → Prop) (a b : α)
    (incoming : ∀ i, edge i a ↔ edge i b)
    (outgoing : ∀ j, edge a j ↔ edge b j) (keep : α → Prop)
    (removed : (∀ i, edge i a → ¬keep i) ∨ (∀ j, edge a j → ¬keep j)) :
    ¬Internal (fun i j => keep i ∧ keep j ∧ edge i j) b := by
  rintro ⟨⟨i,hi,_,e⟩,⟨j,_,hj,f⟩⟩
  rcases removed with low | high
  · exact low i ((incoming i).mpr e) hi
  · exact high j ((outgoing j).mpr f) hj

-- A covering set of representatives suffices even when the original
-- tree starts at an extreme or at an omitted member of a twin class.
theorem representative_first {α : Type} [DecidableEq α]
    (edge : α → α → Prop) (chosen : α → Prop)
    (covers : ∀ i, Internal edge i → ∃ j, chosen j ∧
      (∀ u, edge u i ↔ edge u j) ∧ (∀ u, edge i u ↔ edge j u))
    {d : Nat} (t : Identifies (OrderedBits edge) d) (live : ∃ j, Internal edge j) :
    ∃ j k, chosen j ∧ d = k+1 ∧
      ∀ b, Identifies (restrictBit (OrderedBits edge) j b) k := by
  obtain ⟨i,k,hi,hk,branches⟩ := ordered_internal_first edge t live
  obtain ⟨j,hj,inc,out⟩ := covers i hi
  exact ⟨j,k,hj,hk,fun b => twin_branch edge i j inc out b k (branches b)⟩

-- The implementation joins pivot classes using whole-branch swaps.
-- A chain of swaps need not itself be an involution.
inductive RelatedPivot {α : Type} (edge : α → α → Prop) : α → α → Prop
  | refl (i) : RelatedPivot edge i i
  | swap (s : α → α) (inv : ∀ i, s (s i) = i)
      (preserves : ∀ i j, edge i j → edge (s i) (s j)) (i) :
      RelatedPivot edge i (s i)
  | permute (s r : α → α) (left : ∀ i, r (s i) = i) (right : ∀ i, s (r i) = i)
      (preserves : ∀ i j, edge i j ↔ edge (s i) (s j)) (i) :
      RelatedPivot edge i (s i)
  | dual (s r : α → α) (left : ∀ i, r (s i) = i) (right : ∀ i, s (r i) = i)
      (reverses : ∀ i j, edge i j ↔ edge (s j) (s i)) (i) :
      RelatedPivot edge i (s i)
  | trans {i j k} : RelatedPivot edge i j → RelatedPivot edge j k → RelatedPivot edge i k

-- Unioning the endpoints of a permutation step permits travel in
-- either direction, including for rotations of order greater than two.
theorem related_reverse {α : Type} {edge : α → α → Prop} {i j : α}
    (rel : RelatedPivot edge i j) : RelatedPivot edge j i := by
  induction rel with
  | refl i => exact .refl i
  | swap s inv preserves i =>
    simpa only [inv] using RelatedPivot.swap s inv preserves (s i)
  | permute s r left right preserves i =>
    have back (a b : α) : edge a b ↔ edge (r a) (r b) := by
      simpa only [right] using (preserves (r a) (r b)).symm
    simpa only [left] using RelatedPivot.permute r s right left back (s i)
  | dual s r left right reverses i =>
    have back (a b : α) : edge a b ↔ edge (r b) (r a) := by
      simpa only [right] using (reverses (r b) (r a)).symm
    simpa only [left] using RelatedPivot.dual r s right left back (s i)
  | trans _ _ l r => exact .trans r l

-- Two residual orders on the same number of local positions can use
-- different comparisons. A checked map transports a whole interview.
theorem residual_transfer {α : Type} (a b : α → α → Prop)
    (s r : α → α) (right : ∀ i, s (r i) = i) (flip : Bool)
    (edges : ∀ i j, a i j → if flip then b (s j) (s i) else b (s i) (s j))
    {d : Nat} (tree : Identifies (OrderedBits a) d) : Identifies (OrderedBits b) d := by
  cases flip with
  | false =>
    apply simulate_bit tree (fun x i => x (s i))
    · intro x y _ _ h
      funext j
      simpa only [right] using congrFun h (r j)
    · exact fun _ hx i j e => hx _ _ (edges i j e)
    · exact fun i => ⟨s i,id,fun _ _ => rfl⟩
  | true =>
    apply simulate_bit tree (fun x i => !(x (s i)))
    · intro x y _ _ h
      funext j
      simpa [right] using congrFun h (r j)
    · intro x hx i j e h
      have := hx _ _ (edges i j e)
      cases hj : x (s j) with
      | false => simp [hj]
      | true => simp [this hj] at h
    · exact fun i => ⟨s i,Bool.not,fun _ _ => rfl⟩

theorem residual_equivalent {α : Type} (a b : α → α → Prop)
    (s r : α → α) (left : ∀ i, r (s i) = i) (right : ∀ i, s (r i) = i)
    (flip : Bool)
    (edges : ∀ i j, a i j ↔ if flip then b (s j) (s i) else b (s i) (s j))
    (d : Nat) : Identifies (OrderedBits a) d ↔ Identifies (OrderedBits b) d := by
  refine ⟨residual_transfer a b s r right flip (fun i j => (edges i j).mp), ?_⟩
  apply residual_transfer b a r s left flip
  intro i j e
  cases flip
  · exact (edges _ _).mpr (by simpa [right] using e)
  · exact (edges _ _).mpr (by simpa [right] using e)

#print axioms residual_equivalent

theorem dual_branch {α : Type} {edge : α → α → Prop}
    (s r : α → α) (right : ∀ i, s (r i) = i)
    (reverses : ∀ i j, edge i j ↔ edge (s j) (s i)) (a : α) (v : Bool) (d : Nat)
    (tree : Identifies (restrictBit (OrderedBits edge) a (!v)) d) :
    Identifies (restrictBit (OrderedBits edge) (s a) v) d := by
  apply simulate_bit tree (fun x i => !(x (s i)))
  · intro x y _ _ h
    funext j
    simpa [right] using congrFun h (r j)
  · intro x hx
    refine ⟨?_,congrArg Bool.not hx.2⟩
    intro i j e h
    have := hx.1 _ _ ((reverses i j).mp e)
    cases hj : x (s j) with
    | false => simp [hj]
    | true => simp [this hj] at h
  · exact fun i => ⟨s i,Bool.not,fun _ _ => rfl⟩

-- Transfer a common budget for both answers. A reversal need not
-- preserve the cost of a particular answer.
theorem related_branch {α : Type} {edge : α → α → Prop} {i j : α}
    (rel : RelatedPivot edge i j) (d : Nat)
    (tree : ∀ v, Identifies (restrictBit (OrderedBits edge) i v) d) :
    ∀ v, Identifies (restrictBit (OrderedBits edge) j v) d := by
  induction rel with
  | refl => exact tree
  | swap s inv preserves a =>
    intro v
    apply simulate_bit (tree v) (fun x i => x (s i))
    · intro x y _ _ h
      funext i
      simpa [inv] using congrFun h (s i)
    · intro x hx
      exact ⟨fun i j e => hx.1 _ _ (preserves i j e), hx.2⟩
    · exact fun i => ⟨s i,id,fun _ _ => rfl⟩
  | permute s r _ right preserves a =>
    intro v
    apply simulate_bit (tree v) (fun x i => x (s i))
    · intro x y _ _ h
      funext j
      simpa only [right] using congrFun h (r j)
    · intro x hx
      exact ⟨fun i j e => hx.1 _ _ ((preserves i j).mp e), hx.2⟩
    · exact fun i => ⟨s i,id,fun _ _ => rfl⟩
  | dual s r _ right reverses a =>
    exact fun v => dual_branch s r right reverses a v d (tree (!v))
  | trans _ _ l r => exact r (l tree)

theorem orbit_first {α : Type} [DecidableEq α] (edge : α → α → Prop)
    (chosen : α → Prop)
    (covers : ∀ i, Internal edge i → ∃ j, chosen j ∧ RelatedPivot edge i j)
    {d : Nat} (t : Identifies (OrderedBits edge) d) (live : ∃ j, Internal edge j) :
    ∃ j k, chosen j ∧ d = k+1 ∧
      ∀ b, Identifies (restrictBit (OrderedBits edge) j b) k := by
  obtain ⟨i,k,hi,hk,branches⟩ := ordered_internal_first edge t live
  obtain ⟨j,hj,rel⟩ := covers i hi
  exact ⟨j,k,hj,hk,related_branch rel k branches⟩

#print axioms dual_branch
#print axioms related_reverse
#print axioms orbit_first
#print axioms representative_first
#print axioms twin_branch
#print axioms twin_extreme
#print axioms ordered_internal_first
#print axioms internal_first

-- An adaptive strategy that identifies a schedule must distinguish it
-- from every schedule differing in a single coordinate.
inductive Interview (α : Type) where
  | stop
  | ask (i : α) (low high : Interview α)

def path {α} (x : α → Bool) : Interview α → List α
  | .stop => []
  | .ask i low high => i :: (if x i then path x high else path x low)

def agrees {α} (x : α → Bool) : Interview α → (α → Bool) → Prop
  | .stop, _ => True
  | .ask i low high, y => x i = y i ∧
      (if x i then agrees x high y else agrees x low y)

theorem must_ask {α : Type} (x y : α → Bool) (i : α)
    (same : ∀ j, j ≠ i → x j = y j) (t : Interview α)
    (separates : ¬ agrees x t y) : i ∈ path x t := by
  induction t with
  | stop => simp [agrees] at separates
  | ask j low high l h =>
    rw [path]
    by_cases eq : j = i
    · simp [eq]
    · simp only [agrees, ← same j eq, true_and] at separates
      apply List.mem_cons_of_mem
      cases bit : x j <;> simp [bit] at separates <;> simp
      · exact l separates
      · exact h separates

theorem all_needed {α : Type} (x : α → Bool) (t : Interview α)
    (coords : List α) (distinct : coords.Nodup)
    (neighbors : ∀ i ∈ coords, ∃ y : α → Bool,
      (∀ j, j ≠ i → x j = y j) ∧ ¬ agrees x t y) :
    coords.length ≤ (path x t).length := by
  apply distinct.length_le_of_subset
  intro i hi
  obtain ⟨y, same, sep⟩ := neighbors i hi
  exact must_ask x y i same t sep

def flip {α : Type} [DecidableEq α] (x : α → Bool) (i j : α) : Bool :=
  if j = i then !(x j) else x j

-- Strictness at the center of the neighborhood guarantees every flip
-- still respects the weak order. No completeness of the edge set is needed.
theorem strict_lower {α : Type} [DecidableEq α] (edge : α → α → Prop)
    (x : α → Bool) (strict : ∀ i j, edge i j → x i = false ∧ x j = true)
    (t : Interview α)
    (identifies : ∀ y : α → Bool, (∀ i j, edge i j → y i = true → y j = true) →
      agrees x t y → x = y)
    (coords : List α) (distinct : coords.Nodup) :
    coords.length ≤ (path x t).length := by
  apply all_needed x t coords distinct
  intro k _
  refine ⟨flip x k, ?_, ?_⟩
  · intro j ne
    simp [flip, ne]
  · intro same
    have eq := identifies (flip x k) (by
      intro i j e h
      obtain ⟨lo, hi⟩ := strict i j e
      by_cases hit : i = k
      · have ne : j ≠ k := by
          intro he
          subst i
          subst j
          simp [lo] at hi
        simp [flip, ne, hi]
      · simp [flip, hit, lo] at h) same
    have bad := congrFun eq k
    cases bit : x k <;> simp [flip, bit] at bad

-- Only coordinates on the boundary need to admit a one-bit neighbor.
theorem boundary_subset {α : Type} [DecidableEq α] (edge : α → α → Prop)
    (x : α → Bool) (valid : ∀ i j, edge i j → x i = true → x j = true)
    (t : Interview α)
    (identifies : ∀ y : α → Bool, (∀ i j, edge i j → y i = true → y j = true) →
      agrees x t y → x = y)
    (coords : List α)
    (boundary : ∀ k ∈ coords,
      (∀ i, edge i k → x i = false) ∧ (∀ j, edge k j → x j = true)) :
    coords ⊆ path x t := by
  intro k hk
  obtain ⟨before, after⟩ := boundary k hk
  refine must_ask x (flip x k) k ?_ t ?_
  · intro j ne
    simp [flip, ne]
  · intro same
    have eq := identifies (flip x k) (by
      intro i j e h
      by_cases left : i = k
      · subst i
        by_cases right : j = k
        · subst j; exact h
        · simp [flip, right, after j e]
      · have hi : x i = true := by simpa [flip, left] using h
        by_cases right : j = k
        · subst j
          rw [before i e] at hi
          contradiction
        · simp [flip, right, valid i j e hi]) same
    have bad := congrFun eq k
    cases bit : x k <;> simp [flip, bit] at bad

theorem boundary_lower {α : Type} [DecidableEq α] (edge : α → α → Prop)
    (x : α → Bool) (valid : ∀ i j, edge i j → x i = true → x j = true)
    (t : Interview α)
    (identifies : ∀ y : α → Bool, (∀ i j, edge i j → y i = true → y j = true) →
      agrees x t y → x = y)
    (coords : List α) (distinct : coords.Nodup)
    (boundary : ∀ k ∈ coords,
      (∀ i, edge i k → x i = false) ∧ (∀ j, edge k j → x j = true)) :
    coords.length ≤ (path x t).length :=
  distinct.length_le_of_subset (boundary_subset edge x valid t identifies coords boundary)

-- Choose the witness after seeing the first question. The question
-- itself is absent from the remaining list of necessary coordinates.
theorem conditional_lower {α : Type} [DecidableEq α] (edge : α → α → Prop)
    (i : α) (lo hi : Interview α) (x : α → Bool)
    (valid : ∀ j k, edge j k → x j = true → x k = true)
    (identifies : ∀ y : α → Bool, (∀ j k, edge j k → y j = true → y k = true) →
      agrees x (.ask i lo hi) y → x = y)
    (coords : List α) (distinct : coords.Nodup) (miss : i ∉ coords)
    (boundary : ∀ k ∈ coords,
      (∀ j, edge j k → x j = false) ∧ (∀ j, edge k j → x j = true)) :
    coords.length + 1 ≤ (path x (.ask i lo hi)).length := by
  have nd := List.nodup_cons.mpr ⟨miss, distinct⟩
  apply nd.length_le_of_subset
  intro k hk
  rcases List.mem_cons.mp hk with rfl | h
  · simp [path]
  · exact boundary_subset edge x valid _ identifies coords boundary h

-- A certificate may commit to a single schedule now, or delay the
-- commitment by one answer for every possible next question.
def Delayed {S : Type} (step : S → S → S → Prop) (base : S → Nat) :
    Nat → S → Nat → Prop
  | 0, s, k => k ≤ base s
  | r+1, s, k => k ≤ base s ∨
    (∃ a b, step s a b) ∧
      ∀ a b, step s a b → Delayed step base r a (k-1) ∨ Delayed step base r b (k-1)

theorem delayed_sound {S : Type} {step : S → S → S → Prop} {done : S → Prop}
    {base : S → Nat} (terminal : ∀ s a b, step s a b → ¬done s)
    (sound : ∀ s d, Solves done step s d → base s ≤ d)
    {r s k d} (proof : Delayed step base r s k) (tree : Solves done step s d) :
    k ≤ d := by
  induction r generalizing s k d with
  | zero => exact Nat.le_trans proof (sound _ _ tree)
  | succ r ih =>
    rw [Delayed] at proof
    rcases proof with h | ⟨⟨u,v,e⟩,h⟩
    · exact Nat.le_trans h (sound _ _ tree)
    cases tree with
    | leaf ok => exact (terminal _ _ _ e ok).elim
    | ask move l p =>
      rcases h _ _ move with ha | hb
      · have := ih ha l; omega
      · have := ih hb p; omega

-- A pivot whose two children both fall short refutes a claimed bound.
theorem delayed_refute {S : Type} {step : S → S → S → Prop} {base : S → Nat}
    {r s k a b} (small : base s < k) (pivot : step s a b)
    (l : ¬Delayed step base r a (k-1)) (h : ¬Delayed step base r b (k-1)) :
    ¬Delayed step base (r+1) s k := by
  rw [Delayed]
  rintro (bad | ⟨_,all⟩)
  · omega
  · exact (all _ _ pivot).elim l h

-- With at least two intact adjacent layers, a cut between them
-- supplies w single flips. Answer to retain the larger intact side.
theorem intact_layers {S : Type} {step : S → S → S → Prop}
    {base span : S → Nat} {w : Nat}
    (cut : ∀ s, 2 ≤ span s → w ≤ base s)
    (live : ∀ s, 2 ≤ span s → ∃ a b, step s a b)
    (split : ∀ s a b, step s a b → span s / 2 ≤ max (span a) (span b))
    (r : Nat) (s : S) (large : 2^(r+1) ≤ span s) :
    Delayed step base r s (w+r) := by
  induction r generalizing s with
  | zero => exact cut s (by simpa using large)
  | succ r ih =>
    rw [Nat.pow_succ] at large
    have pos : 1 ≤ 2^(r+1) := Nat.one_le_pow _ _ (by decide)
    rw [Delayed]
    refine Or.inr ⟨live s (by omega), ?_⟩
    intro a b h
    have := split s a b h
    rw [show w + (r+1) - 1 = w+r by omega]
    by_cases ha : 2^(r+1) ≤ span a
    · exact Or.inl (ih a ha)
    · exact Or.inr (ih b (by omega))

-- If no residual cut can supply more than w flips, fewer rounds
-- cannot give the same bound.
theorem delayed_limit {S : Type} {step : S → S → S → Prop}
    {base : S → Nat} {w : Nat} (cap : ∀ s, base s ≤ w)
    {r s k} (h : Delayed step base r s k) : k ≤ w + r := by
  induction r generalizing s k with
  | zero => exact Nat.le_trans h (cap s)
  | succ r ih =>
    rw [Delayed] at h
    rcases h with small | ⟨⟨a,b,e⟩,all⟩
    · have := cap s; omega
    · rcases all a b e with l | u
      · have := ih l; omega
      · have := ih u; omega

-- After the representative cut, all layers except its neighbors
-- are fixed by a representative strictly above or below them.
theorem outside_cut (bit : Nat → Nat → Bool) (width : Nat → Nat) (n cut : Nat)
    (hc : cut ≤ n) (pos : ∀ i, i < n → 0 < width i)
    (ordered : ∀ i j a b, i < j → j < n → a < width i → b < width j →
      bit i a = true → bit j b = true)
    (reps : ∀ i, i < n → (bit i 0 = true ↔ cut ≤ i))
    (i a : Nat) (hi : i < n) (ha : a < width i) :
    (i+1 < cut → bit i a = false) ∧ (cut < i → bit i a = true) := by
  constructor
  · intro h
    cases e : bit i a with
    | false => rfl
    | true =>
      have := (reps (i+1) (by omega)).mp
        (ordered i (i+1) a 0 (by omega) (by omega) ha (pos _ (by omega)) e)
      omega
  · intro h
    exact ordered cut i 0 a h hi (pos cut (by omega)) ha ((reps cut (by omega)).mpr (by omega))

-- Completing missing comparisons restricts the set of schedules.
-- An interview correct for the sparse order must still distinguish
-- every schedule of the complete order.
theorem completion_lower {α : Type} (sparse full : α → α → Prop)
    (sub : ∀ i j, sparse i j → full i j) (t : Interview α)
    (identifies : ∀ x y, (∀ i j, sparse i j → x i = true → x j = true) →
      (∀ i j, sparse i j → y i = true → y j = true) → agrees x t y → x = y)
    (x y : α → Bool) (vx : ∀ i j, full i j → x i = true → x j = true)
    (vy : ∀ i j, full i j → y i = true → y j = true)
    (same : agrees x t y) : x = y :=
  identifies x y (fun i j e => vx i j (sub i j e))
    (fun i j e => vy i j (sub i j e)) same

-- Only comparisons touching the chosen representative (index zero)
-- are needed outside the two layers straddling the cut.
theorem anchored_outside (bit : Nat → Nat → Bool) (width : Nat → Nat) (n cut : Nat)
    (hc : cut ≤ n)
    (up : ∀ i a, i+1 < n → a < width i → bit i a = true → bit (i+1) 0 = true)
    (down : ∀ i a, i+1 < n → a < width (i+1) → bit i 0 = true → bit (i+1) a = true)
    (reps : ∀ i, i < n → (bit i 0 = true ↔ cut ≤ i))
    (i a : Nat) (hi : i < n) (ha : a < width i) :
    (i+1 < cut → bit i a = false) ∧ (cut < i → bit i a = true) := by
  constructor
  · intro h
    cases e : bit i a with
    | false => rfl
    | true =>
      have := (reps (i+1) (by omega)).mp (up i a (by omega) ha e)
      omega
  · intro h
    cases i with
    | zero => omega
    | succ j => exact down j a hi ha ((reps j (by omega)).mpr (by omega))

-- Read the lower side first. An upper reading may be omitted exactly
-- where an observed high predecessor already fixes it.
theorem sparse_finish {α β : Type} (edge : α → β → Prop)
    (a b : α → Bool) (x y : β → Bool)
    (vx : ∀ i j, edge i j → a i = true → x j = true)
    (vy : ∀ i j, edge i j → b i = true → y j = true)
    (lower : ∀ i, a i = b i)
    (asked : ∀ j, (¬∃ i, edge i j ∧ a i = true) → x j = y j) : x = y := by
  funext j
  by_cases h : ∃ i, edge i j ∧ a i = true
  · obtain ⟨i,e,v⟩ := h
    rw [vx i j e v, vy i j e ((lower i).symm.trans v)]
  · exact asked j h

-- A path a ≤ m ≤ b saves a when m is low, b when m is high.
-- Paths may share middle readings; all their outer endpoints are distinct.
def saved {α ι : Type} (a m b : ι → α) (x : α → Bool) (i : ι) :=
  if x (m i) then b i else a i

theorem saved_agree {α ι : Type} (a m b : ι → α) (x y : α → Bool)
    (ok : ∀ z, (z = x ∨ z = y) → ∀ i,
      (z (a i) = true → z (m i) = true) ∧ (z (m i) = true → z (b i) = true))
    (same : ∀ i, x (m i) = y (m i)) (i : ι) :
    x (saved a m b x i) = y (saved a m b x i) := by
  have hx := ok x (.inl rfl) i
  have hy := ok y (.inr rfl) i
  have eq := same i
  unfold saved
  split <;> grind

theorem matching_budget {α ι : Type} (a m b : ι → α) (x : α → Bool)
    (pairs : List ι) (unique : pairs.Nodup)
    (disjoint : ∀ i j, a i = a j ∨ a i = b j ∨ b i = a j ∨ b i = b j → i = j)
    (asked all : List α) (once : asked.Nodup)
    (skip : ∀ i ∈ pairs, saved a m b x i ∉ asked)
    (inside : asked ++ pairs.map (saved a m b x) ⊆ all) :
    asked.length + pairs.length ≤ all.length := by
  have inj : Function.Injective (saved a m b x) := by
    intro i j h
    apply disjoint
    unfold saved at h
    split at h <;> split at h <;> grind
  have nd : (asked ++ pairs.map (saved a m b x)).Nodup := by
    rw [List.nodup_append]
    refine ⟨once, unique.map _ (fun _ _ h eq => h (inj eq)), ?_⟩
    intro v h w g eq
    obtain ⟨i,hi,rfl⟩ := List.mem_map.mp g
    exact skip i hi (eq ▸ h)
  simpa using nd.length_le_of_subset inside

#print axioms saved_agree
#print axioms matching_budget
#print axioms completion_lower
#print axioms anchored_outside
#print axioms sparse_finish

-- The representative search has n+1 possible cuts. Its fuel plus
-- the two adjacent widths minus their representatives matches the
-- intact-layer lower bound. A missing edge layer costs zero.
theorem alternating_budget (n r w a b cut : Nat) (upper : n < 2^(r+2))
    (hc : cut ≤ n) (widths : (a-1) + (b-1) ≤ w-2) (two : 2 ≤ w) :
    locate (fun m => (m+1)/2) (r+2) (n+1) cut = cut ∧
    (r+2) + (a-1) + (b-1) ≤ w+r := by
  constructor
  · exact locate_exact (half_checked (n+1)) _ _ _ (by omega) (by omega) (by omega)
  · omega

theorem alternating_lower {S : Type} {step : S → S → S → Prop} {done : S → Prop}
    {base span : S → Nat} {w : Nat}
    (terminal : ∀ s a b, step s a b → ¬done s)
    (sound : ∀ s d, Solves done step s d → base s ≤ d)
    (cut : ∀ s, 2 ≤ span s → w ≤ base s)
    (cap : ∀ s, base s ≤ w)
    (live : ∀ s, 2 ≤ span s → ∃ a b, step s a b)
    (split : ∀ s a b, step s a b → span s / 2 ≤ max (span a) (span b))
    (r : Nat) (s : S) (large : 2^(r+1) ≤ span s) :
    (∀ d, Solves done step s d → w+r ≤ d) ∧
    (∀ q, Delayed step base q s (w+r) → r ≤ q) := by
  constructor
  · intro d tree
    exact delayed_sound terminal sound (intact_layers cut live split r s large) tree
  · intro q proof
    have := delayed_limit cap proof
    omega

-- On a pure cut, all readings in both adjacent layers are necessary.
-- Split questions use distinct layers, so at most one per neighboring
-- layer can pay this obligation. The rest must occur on unary steps.
theorem charge_repeats {α : Type} (layer : α → Nat) (neighbors : List Nat)
    (needed splits unary : List α) (distinct : needed.Nodup)
    (once : (splits.map layer).Nodup)
    (adjacent : ∀ i ∈ needed, layer i ∈ neighbors)
    (asked : needed ⊆ splits ++ unary) :
    needed.length - neighbors.length ≤ unary.length := by
  let near := fun i => decide (layer i ∈ neighbors)
  have sub : needed ⊆ splits.filter near ++ unary := by
    intro i h
    rcases List.mem_append.mp (asked h) with l | r
    · exact List.mem_append.mpr (.inl (List.mem_filter.mpr ⟨l, by simpa [near] using adjacent i h⟩))
    · exact List.mem_append.mpr (.inr r)
  have nd : ((splits.filter near).map layer).Nodup :=
    ((List.filter_sublist (p := near) (l := splits)).map layer).nodup once
  have used : ((splits.filter near).map layer).length ≤ neighbors.length := by
    apply nd.length_le_of_subset
    intro j hj
    obtain ⟨i,h,rfl⟩ := List.mem_map.mp hj
    simpa [near] using (List.mem_filter.mp h).2
  have bound := distinct.length_le_of_subset sub
  simp only [List.length_append] at bound
  simp only [List.length_map] at used
  omega

-- Project an interview onto the cuts. A question either separates
-- two intervals of cuts, or leaves only one nonempty branch. Each
-- terminal cost must be covered by unary questions along its path.
inductive CutProjection : List Nat → Nat → Nat → Prop
  | leaf {c d u} : c ≤ u → CutProjection [c] d u
  | unary {cs d u} : CutProjection cs d (u+1) → CutProjection cs (d+1) u
  | split {cs ds d u} : CutProjection cs d u → CutProjection ds d u →
      CutProjection (cs ++ ds) (d+1) u

def pack : List Nat → Nat → Nat
  | [], x => x
  | c :: cs, x =>
    let size := 2^c
    pack cs (((x + size - 1) / size + 1) * size)

theorem pack_append (cs ds : List Nat) (x : Nat) :
    pack (cs ++ ds) x = pack ds (pack cs x) := by
  induction cs generalizing x with
  | nil => rfl
  | cons c cs ih => simp only [List.cons_append, pack]; apply ih

-- Starting no later than an aligned interval of height d+u, greedy
-- packing finishes no later than its end, for any legal projection.
theorem pack_fits {cs d u} (tree : CutProjection cs d u) (x k : Nat)
    (start : x ≤ k * 2^(d+u)) : pack cs x ≤ (k+1) * 2^(d+u) := by
  induction tree generalizing x k with
  | @leaf c d u h =>
    have size : 0 < 2^c := Nat.pow_pos (by decide)
    obtain ⟨m,hm⟩ : ∃ m, 2^(d+u) = m * 2^c :=
      ⟨2^(d+u-c), by rw [← Nat.pow_add, Nat.sub_add_cancel (by omega)]⟩
    rw [hm, ← Nat.mul_assoc] at start ⊢
    have pos : 0 < m := Nat.pos_of_ne_zero (by
      intro z
      rw [z, Nat.zero_mul] at hm
      have positive : 0 < 2^(d+u) := Nat.pow_pos (by decide)
      omega)
    simp only [pack]
    apply Nat.mul_le_mul_right
    have bound : (x + 2^c - 1) / 2^c < k*m+1 := by
      rw [Nat.div_lt_iff_lt_mul size, Nat.add_mul, Nat.one_mul]
      omega
    rw [Nat.add_mul, Nat.one_mul]
    omega
  | @unary cs d u _ ih =>
    rw [Nat.succ_add, ← Nat.add_succ] at start ⊢
    exact ih x k start
  | @split cs ds d u _ _ l r =>
    rw [Nat.succ_add, Nat.pow_succ, ← Nat.mul_assoc, Nat.mul_right_comm k] at start
    rw [pack_append, Nat.succ_add, Nat.pow_succ, ← Nat.mul_assoc, Nat.mul_right_comm (k+1)]
    rw [show (k+1)*2 = k*2+1+1 by omega]
    exact r _ _ (l _ _ start)

theorem ordered_capacity {cs d} (tree : CutProjection cs d 0) :
    pack cs 0 ≤ 2^d := by
  simpa using pack_fits tree 0 0 (Nat.zero_le _)

#print axioms charge_repeats
#print axioms ordered_capacity
#print axioms alternating_budget
#print axioms alternating_lower
#print axioms intact_layers
#print axioms delayed_limit
#print axioms outside_cut
#print axioms delayed_sound
#print axioms delayed_refute
#print axioms conditional_lower
#print axioms boundary_lower
#print axioms strict_lower
#print axioms all_needed
#print axioms worst_case
#print axioms independent_lower
#print axioms independent
#print axioms separator
#print axioms locate_exact
#print axioms half_checked
#print axioms capacity
end QuestionBook

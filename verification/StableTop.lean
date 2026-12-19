import Std

namespace StableTop
variable {α : Type} (le : α → α → Bool)

-- A right fold visits later rows first, so the incoming row wins ties.
def place (x : α) : List α → List α
  | [] => [x]
  | y :: ys => if le x y then x :: y :: ys else y :: place x ys

def bounded (k : Nat) : List α → List α
  | [] => []
  | x :: xs => (place le x (bounded k xs)).take k

private theorem truncate (x : α) (xs : List α) (k : Nat) :
    (place le x (xs.take k)).take k = (place le x xs).take k := by
  induction k generalizing xs with
  | zero => simp
  | succ k ih =>
    cases xs with
    | nil => rfl
    | cons y ys =>
      cases h : le x y with
      | true => cases k <;> simp [place, h, List.take_take]
      | false => simp [place, h, ih]

private theorem place_split (x : α) (pre post : List α)
    (before : ∀ b ∈ pre, (!le x b) = true)
    (after : ∀ b ∈ post, le x b = true) :
    place le x (pre ++ post) = pre ++ x :: post := by
  induction pre with
  | nil =>
    cases post with
    | nil => rfl
    | cons y ys => simp [place, after y (by simp)]
  | cons y ys ih =>
    have h : le x y = false := by simpa using before y (by simp)
    simp [place, h, ih (fun b hb => before b (by simp [hb]))]

theorem prefix_eq (trans : ∀ a b c, le a b → le b c → le a c)
    (total : ∀ a b, (le a b || le b a) = true) (k : Nat) (xs : List α) :
    bounded le k xs = (xs.mergeSort le).take k := by
  induction xs with
  | nil => simp [bounded]
  | cons x xs ih =>
    obtain ⟨pre,post,full,tail,before⟩ := List.mergeSort_cons trans total x xs
    have sorted := List.pairwise_mergeSort trans total (x :: xs)
    rw [full] at sorted
    have after := (List.pairwise_cons.mp (List.pairwise_append.mp sorted).2.1).1
    rw [bounded, ih, truncate, tail, place_split le x pre post before after, full]

abbrev Row := Int × Nat
def rank (desc : Bool) (a b : Row) : Bool :=
  if desc then decide (b.2 ≤ a.2) else decide (a.2 ≤ b.2)

-- None models a strict take failure. Keep the ordered keys, not just a product.
def strictKeys (k : Nat) (rows : List Row) : Option (List Int) :=
  if k ≤ rows.length then some ((rows.take k).map Prod.fst) else none

theorem correct (desc : Bool) (k : Nat) (rows : List Row) :
    strictKeys k (bounded (rank desc) k rows) =
    strictKeys k (rows.mergeSort (rank desc)) := by
  have trans : ∀ a b c, rank desc a b → rank desc b c → rank desc a c := by
    cases desc <;> simp [rank] <;> intros <;> omega
  have total : ∀ a b, (rank desc a b || rank desc b a) = true := by
    cases desc <;> simp [rank] <;> intros <;> omega
  rw [prefix_eq _ trans total]
  simp [strictKeys, List.take_take, Nat.le_min]

-- Other producers share the same observation: ordered values or short failure.
def strict (k : Nat) (xs : List Int) : Option (List Int) :=
  if k ≤ xs.length then some (xs.take k) else none

-- A strict outer take may fail even when a smaller request succeeds.
-- Both inequalities are required for substitution on the admitted domain.
theorem projectPrefix {k cap : Nat} {xs : List Int}
    (fit : k ≤ cap) (enough : cap ≤ xs.length) :
    (strict cap xs).bind (strict k) = strict k xs := by
  simp [strict, enough, Nat.le_trans fit enough, List.take_take, Nat.min_eq_left fit, fit]

theorem projectKeys {k cap : Nat} {rows : List Row}
    (fit : k ≤ cap) (enough : cap ≤ rows.length) :
    (strictKeys cap rows).bind (strict k) = strictKeys k rows := by
  simpa [strict, strictKeys, List.map_take] using
    projectPrefix (xs := rows.map Prod.fst) fit (by simpa using enough)

private theorem strict_take (k : Nat) (xs : List Int) :
    strict k (xs.take k) = strict k xs := by
  simp [strict, List.take_take, Nat.le_min]

def ascending (x y : Int) : Bool := decide (x ≤ y)

theorem smallest_correct (k : Nat) (xs : List Int) :
    strict k (bounded ascending k xs) = strict k (xs.mergeSort ascending) := by
  have trans : ∀ a b c, ascending a b → ascending b c → ascending a c := by
    simp [ascending]
    intros
    omega
  have total : ∀ a b, (ascending a b || ascending b a) = true := by
    simp [ascending]
    intros
    omega
  rw [prefix_eq _ trans total, strict_take]

def reversedSuffix (k : Nat) (xs : List Int) := (xs.drop (xs.length - k)).reverse

theorem reverse_correct (k : Nat) (xs : List Int) :
    strict k (reversedSuffix k xs) = strict k xs.reverse := by
  rw [reversedSuffix, ← List.take_reverse, strict_take]

def positive (x : Int) := decide (0 < x)

-- Stop as soon as the quota is filled, even when more input remains.
def matchesUpTo : Nat → List Int → List Int
  | 0, _ => []
  | _ + 1, [] => []
  | k + 1, x :: xs =>
    if positive x then x :: matchesUpTo k xs else matchesUpTo (k + 1) xs

theorem positive_correct (k : Nat) (xs : List Int) :
    strict k (matchesUpTo k xs) = strict k (xs.filter positive) := by
  have eq : matchesUpTo k xs = (xs.filter positive).take k := by
    induction xs generalizing k with
    | nil => cases k <;> simp [matchesUpTo]
    | cons x xs ih =>
      cases k with
      | zero => simp [matchesUpTo]
      | succ k => cases h : positive x <;> simp [matchesUpTo, h, ih]
  rw [eq, strict_take]

-- Selection contracts are independent of the prefix optimization above.
-- Every occurrence strictly better than any selected value is retained.
-- In particular this holds at the cutoff; inclusion bounds ties there.
def Ordered (desc : Bool) (ys : List Int) : Prop :=
  ys.Pairwise (fun a b => if desc then b ≤ a else a ≤ b)

def better (largest : Bool) (bound a : Int) : Bool :=
  if largest then decide (bound < a) else decide (a < bound)

def Selects (largest : Bool) (xs ys : List Int) : Prop :=
  (∀ a, ys.count a ≤ xs.count a) ∧
  ∀ bound ∈ ys, ys.countP (better largest bound) = xs.countP (better largest bound)

private theorem prefix_contract (largest : Bool) (k : Nat) (xs sorted : List Int)
    (h : k ≤ xs.length) (perm : sorted.Perm xs) (ord : Ordered largest sorted) :
    (sorted.take k).length = k ∧ Selects largest xs (sorted.take k) ∧
      Ordered largest (sorted.take k) := by
  have split := List.take_append_drop k sorted
  unfold Ordered at ord
  rw [← split, List.pairwise_append] at ord
  refine ⟨by simp [List.length_take, perm.length_eq, Nat.min_eq_left h], ⟨?_, ?_⟩, ord.1⟩
  · intro a
    have eq := perm.count_eq a
    rw [← split, List.count_append] at eq
    omega
  · intro bound mem
    have zero : (sorted.drop k).countP (better largest bound) = 0 := by
      apply List.countP_eq_zero.mpr
      intro a ha
      have le := ord.2.2 bound mem a ha
      cases largest <;> simp [better] at le ⊢ <;> omega
    have eq := perm.countP_eq (better largest bound)
    rw [← split, List.countP_append, zero, Nat.add_zero] at eq
    exact eq

-- First reversal chooses the end of the sorted list. The second only
-- affects presentation. Both switches are independent of the quota.
def orient (rev : Bool) (xs : List Int) := if rev then xs.reverse else xs

theorem selection_contract (largest flip : Bool) (k : Nat) (xs : List Int)
    (h : k ≤ xs.length) :
    let sorted := orient largest (xs.mergeSort ascending)
    let ys := orient flip (sorted.take k)
    (strict k sorted).map (orient flip) = some ys ∧
      ys.length = k ∧ Selects largest xs ys ∧ Ordered (largest != flip) ys := by
  have trans : ∀ a b c, ascending a b → ascending b c → ascending a c := by
    simp [ascending]; intros; omega
  have total : ∀ a b, (ascending a b || ascending b a) = true := by
    simp [ascending]; intros; omega
  have asc : (xs.mergeSort ascending).Pairwise (· ≤ ·) := by
    simpa [ascending] using List.pairwise_mergeSort trans total xs
  let sorted := orient largest (xs.mergeSort ascending)
  have perm : sorted.Perm xs := by
    have p := List.mergeSort_perm xs ascending
    cases largest
    · exact p
    · exact (List.reverse_perm _).trans p
  have ord : Ordered largest sorted := by
    cases largest <;> simpa [Ordered, sorted, orient, List.pairwise_reverse] using asc
  obtain ⟨len, sel, order⟩ := prefix_contract largest k xs sorted h perm ord
  have ok : strict k sorted = some (sorted.take k) := by
    simp [strict, perm.length_eq, h]
  refine ⟨congrArg (Option.map (orient flip)) ok, ?_, ?_, ?_⟩
  · cases flip <;> simpa [sorted, orient] using len
  · cases flip <;> simpa [sorted, orient, Selects] using sel
  · cases largest <;> cases flip <;>
      simpa [Ordered, orient, List.pairwise_reverse, sorted] using order

-- Local laws for proof generation. Before take, track a permutation of
-- the eligible input pool and an optional order. After take, keep the
-- selection direction independent of presentation.
namespace Flow

def Pool (base ys : List Int) (order : Option Bool) : Prop :=
  ys.Perm base ∧ ∀ d, order = some d → Ordered d ys

def Pick (base ys : List Int) (k : Nat) (largest desc : Bool) : Prop :=
  ys.length = k ∧ Selects largest base ys ∧ Ordered desc ys

variable {base ys : List Int} {o : Option Bool} {d largest : Bool} {k : Nat}

theorem start (xs : List Int) : Pool xs xs none := by
  exact ⟨List.Perm.refl _, by simp⟩

private theorem sorted (xs : List Int) : Ordered false (xs.mergeSort ascending) := by
  have trans : ∀ a b c, ascending a b → ascending b c → ascending a c := by
    simp [ascending]; intros; omega
  have total : ∀ a b, (ascending a b || ascending b a) = true := by
    simp [ascending]; intros; omega
  simpa [ascending, Ordered] using List.pairwise_mergeSort trans total xs

private theorem reversed (h : Ordered d ys) : Ordered (!d) ys.reverse := by
  cases d <;> simpa [Ordered, List.pairwise_reverse] using h

theorem sort (p : Pool base ys o) :
    Pool base (ys.mergeSort ascending) (some false) := by
  refine ⟨(List.mergeSort_perm _ _).trans p.1, ?_⟩
  intro b eq
  rw [← Option.some.inj eq]
  exact sorted _

theorem reverse (p : Pool base ys o) :
    Pool base ys.reverse (o.map Bool.not) := by
  refine ⟨(List.reverse_perm _).trans p.1, ?_⟩
  cases o with
  | none => simp
  | some b =>
    intro a eq
    have : (!b) = a := Option.some.inj eq
    rw [← this]
    exact reversed (p.2 b rfl)

theorem filter (p : Pool base ys o) :
    Pool (base.filter positive) (ys.filter positive) o :=
  ⟨p.1.filter positive, fun b eq => List.Pairwise.filter positive (p.2 b eq)⟩

theorem take (p : Pool base ys (some d)) (h : k ≤ base.length) :
    strict k ys = some (ys.take k) ∧ Pick base (ys.take k) k d d := by
  exact ⟨by simp [strict, p.1.length_eq, h],
    prefix_contract d k base ys h p.1 (p.2 d rfl)⟩

private theorem reorder {zs : List Int} {e : Bool} (p : Pick base ys k largest d)
    (perm : zs.Perm ys) (ord : Ordered e zs) : Pick base zs k largest e := by
  refine ⟨perm.length_eq.trans p.1, ⟨?_, ?_⟩, ord⟩
  · intro a
    rw [perm.count_eq a]
    exact p.2.1.1 a
  · intro bound mem
    rw [perm.countP_eq]
    exact p.2.1.2 bound (perm.subset mem)

theorem sortPick (p : Pick base ys k largest d) :
    Pick base (ys.mergeSort ascending) k largest false :=
  reorder p (List.mergeSort_perm _ _) (sorted _)

theorem reversePick (p : Pick base ys k largest d) :
    Pick base ys.reverse k largest (!d) :=
  reorder p (List.reverse_perm _) (reversed p.2.2)

end Flow

-- Keep the first occurrence of each key, with its original multiplicity.
def firstKeys : List Int → List Int
  | [] => []
  | x :: xs => x :: (firstKeys xs).filter (· != x)

theorem firstKeys_nodup (xs : List Int) : (firstKeys xs).Nodup := by
  induction xs with
  | nil => simp [firstKeys]
  | cons x xs ih =>
    rw [firstKeys, List.nodup_cons]
    exact ⟨by simp, ih.sublist List.filter_sublist⟩

theorem firstKeys_mem (a : Int) (xs : List Int) : a ∈ firstKeys xs ↔ a ∈ xs := by
  induction xs with
  | nil => simp [firstKeys]
  | cons x xs ih =>
    by_cases h : a = x <;> simp [firstKeys, h, ih]

def frequencyRows (xs : List Int) : List Row :=
  (firstKeys xs).map fun a => (a, xs.count a)

-- A certificate partitions the table into selected and omitted rows.
-- Every selected row outranks or ties every omitted row. For each count
-- separately, the selected rows form a prefix in original encounter order.
def FrequencyResult (desc : Bool) (xs ys : List Int) : Prop :=
  ys.Nodup ∧ ∃ kept rest : List Row,
    ys = kept.map Prod.fst ∧
    (kept ++ rest).Perm (frequencyRows xs) ∧
    kept.Pairwise (fun a b => rank desc a b = true) ∧
    (∀ a ∈ kept, ∀ b ∈ rest, rank desc a b = true) ∧
    ∀ n : Nat, (kept.filter (fun r => r.2 == n)).IsPrefix
      ((frequencyRows xs).filter (fun r => r.2 == n))

namespace Flow

def Table (xs : List Int) (rows : List Row) : Prop :=
  rows = frequencyRows xs ∧ (rows.map Prod.fst).Nodup ∧ rows.length = (firstKeys xs).length

theorem frequencies (xs : List Int) : Table xs (frequencyRows xs) := by
  refine ⟨rfl, ?_, by simp [frequencyRows]⟩
  simpa [frequencyRows, Function.comp_def] using firstKeys_nodup xs

def Ranked (desc : Bool) (xs : List Int) (sorted : List Row) : Prop :=
  sorted.Perm (frequencyRows xs) ∧ (sorted.map Prod.fst).Nodup ∧
  sorted.length = (firstKeys xs).length ∧
  sorted.Pairwise (fun a b => rank desc a b = true) ∧
  ∀ n : Nat, (frequencyRows xs).filter (fun r => r.2 == n) =
    sorted.filter (fun r => r.2 == n)

theorem rankKeys (desc : Bool) {xs : List Int} {rows : List Row} (t : Table xs rows) :
    Ranked desc xs (rows.mergeSort (rank desc)) := by
  let sorted := rows.mergeSort (rank desc)
  have trans : ∀ a b c, rank desc a b → rank desc b c → rank desc a c := by
    cases desc <;> simp [rank] <;> intros <;> omega
  have total : ∀ a b, (rank desc a b || rank desc b a) = true := by
    cases desc <;> simp [rank] <;> intros <;> omega
  have perm : sorted.Perm rows := List.mergeSort_perm _ _
  refine ⟨by rw [← t.1]; exact perm, (perm.map Prod.fst).nodup_iff.mpr t.2.1,
    perm.length_eq.trans t.2.2, List.pairwise_mergeSort trans total rows, ?_⟩
  intro n
  rw [← t.1]
  let p := fun r : Row => r.2 == n
  have tied : (rows.filter p).Pairwise (fun a b => rank desc a b = true) := by
    apply List.pairwise_iff_getElem.mpr
    intro i j hi hj _
    have a := (List.mem_filter.mp (List.getElem_mem hi)).2
    have b := (List.mem_filter.mp (List.getElem_mem hj)).2
    simp only [p, beq_iff_eq] at a b
    simp [rank, p, a, b]
  have sub : (rows.filter p).Sublist sorted :=
    List.sublist_mergeSort trans total tied List.filter_sublist
  apply List.Sublist.eq_of_length _ (perm.filter p).length_eq.symm
  simpa [List.filter_filter] using sub.filter p

theorem takeKeys {desc : Bool} {xs : List Int} {sorted : List Row} {k : Nat}
    (r : Ranked desc xs sorted) (h : k ≤ (firstKeys xs).length) :
    let ys := (sorted.take k).map Prod.fst
    strictKeys k sorted = some ys ∧ ys.length = k ∧ FrequencyResult desc xs ys := by
  obtain ⟨perm, unique, len, ordered, stable⟩ := r
  have enough : k ≤ sorted.length := by rw [len]; exact h
  have split := List.take_append_drop k sorted
  have both := List.pairwise_append.mp (split.symm ▸ ordered :
    (sorted.take k ++ sorted.drop k).Pairwise (fun a b => rank desc a b = true))
  refine ⟨ite_eq_left enough, (List.length_map _).trans (List.length_take_of_le enough),
    unique.sublist ((List.take_sublist k sorted).map Prod.fst),
    sorted.take k, sorted.drop k, rfl, by rw [split]; exact perm, both.1, both.2.2, ?_⟩
  intro n
  rw [stable n]
  exact (List.take_prefix k sorted).filter _

-- Each request specifies a direction and a strict quota. All consumers read
-- the same immutable table, including when a request is too large.
def answer (rows : List Row) (q : Bool × Nat) :=
  strictKeys q.2 (rows.mergeSort (rank q.1))

theorem sharedRanks {xs : List Int} {rows : List Row} (table : Table xs rows)
    (qs : List (Bool × Nat)) :
    qs.map (answer rows) = qs.map (fun q => answer (frequencyRows xs) q) ∧
    ∀ q ∈ qs, q.2 ≤ (firstKeys xs).length →
      ∃ ys, answer rows q = some ys ∧ ys.length = q.2 ∧ FrequencyResult q.1 xs ys := by
  refine ⟨by rw [table.1], ?_⟩
  intro q _ h
  exact ⟨_, takeKeys (rankKeys q.1 table) h⟩

end Flow

-- Forward simulation of a pair of eager, slot-numbered graphs. A changed
-- slot carries only a strict-prefix guarantee; every reader must discharge it.
namespace Graph

inductive Value where
  | vec (xs : List Int)
  | rows (xs : List Row)
  | other (id : Nat)
  | integer (x : Int)
  | real (bits : Nat)
  | reals (bits : List Nat)

inductive Producer where
  | sort | rev | pos | keys (desc : Bool)
  deriving DecidableEq

inductive Node where
  | full (p : Producer) (src : Nat)
  | limit (p : Producer) (src k : Nat)
  | take (src k : Nat)
  | op (tag lhs rhs : Nat)
  deriving DecidableEq

abbrev Store := Nat → Value
abbrev Mask := Nat → Option Nat
abbrev Fields := List (List Nat × Nat)
-- Unchanged operations may fail. Quantify over their interpretation, so
-- no laws about machine arithmetic or the frequency implementation are needed.
abbrev Ops := Nat → Value → Value → Option Value

def produce (cap : Option Nat) : Producer → Value → Value
  | .sort, .vec xs => .vec (match cap with
    | none => xs.mergeSort ascending | some k => bounded ascending k xs)
  | .rev, .vec xs => .vec (match cap with
    | none => xs.reverse | some k => reversedSuffix k xs)
  | .pos, .vec xs => .vec (match cap with
    | none => xs.filter positive | some k => matchesUpTo k xs)
  | .keys d, .rows xs => .vec ((match cap with
    | none => xs.mergeSort (rank d) | some k => bounded (rank d) k xs).map Prod.fst)
  | _, _ => .other 0

def observe (k : Nat) : Value → Option Value
  | .vec xs => (strict k xs).map Value.vec
  | _ => none

theorem limited (k : Nat) (p : Producer) (v : Value) :
    observe k (produce (some k) p v) = observe k (produce none p v) := by
  cases p <;> cases v <;> try rfl
  · exact congrArg (Option.map Value.vec) (smallest_correct _ _)
  · exact congrArg (Option.map Value.vec) (reverse_correct _ _)
  · exact congrArg (Option.map Value.vec) (positive_correct _ _)
  · rename_i d rows
    simpa [observe, produce, strict, strictKeys, List.map_take] using
      congrArg (Option.map Value.vec) (correct d k rows)

def step (ops : Ops) (s : Store) : Node → Option Value
  | .full p i => some (produce none p (s i))
  | .limit p i k => some (produce (some k) p (s i))
  | .take i k => observe k (s i)
  | .op tag i j => ops tag (s i) (s j)

def put {α : Type} (s : Nat → α) (i : Nat) (v : α) : Nat → α :=
  fun j => if j = i then v else s j

def run (ops : Ops) (out : Fields) (n : Nat) (s : Store) :
    List Node → Option (List (List Nat × Value))
  | [] => some (out.map fun f => (f.1, s f.2))
  | x :: xs => (step ops s x).bind fun v => run ops out (n+1) (put s n v) xs

def Related (m : Mask) (a b : Store) : Prop :=
  ∀ i, match m i with
    | none => a i = b i
    | some k => observe k (a i) = observe k (b i)

-- The constructors unify both graphs. The certificate cannot redirect
-- edges or skip a node, including nodes whose results are never returned.
inductive Cert (out : Fields) : Nat → Mask → List Node → List Node → Prop where
  | done (h : out.all (fun f => (m f.2).isNone) = true) : Cert out n m [] []
  | op (hi : m i = none) (hj : m j = none)
      (tail : Cert out (n+1) m xs ys) :
      Cert out n m (.op t i j :: xs) (.op t i j :: ys)
  | full (hi : m i = none) (tail : Cert out (n+1) m xs ys) :
      Cert out n m (.full p i :: xs) (.full p i :: ys)
  | limit (hi : m i = none) (tail : Cert out (n+1) (put m n (some k)) xs ys) :
      Cert out n m (.full p i :: xs) (.limit p i k :: ys)
  | take (hi : m i = none ∨ m i = some k) (tail : Cert out (n+1) m xs ys) :
      Cert out n m (.take i k :: xs) (.take i k :: ys)

variable {m : Mask} {a b : Store} {i n : Nat} {xs ys : List Node} {out : Fields}

theorem Related.eq (r : Related m a b) (h : m i = none) : a i = b i := by
  simpa [h] using r i

theorem Related.same (r : Related m a b) (v : Value) :
    Related m (put a n v) (put b n v) := by
  intro j
  by_cases h : j = n
  · subst j; cases e : m n <;> simp [put]
  · simpa [put, h] using r j

theorem Related.take (r : Related m a b) (h : m i = none ∨ m i = some k) :
    observe k (a i) = observe k (b i) := by
  rcases h with h | h
  · rw [r.eq h]
  · simpa [h] using r i

theorem sound (ops : Ops) (c : Cert out n m xs ys) (r : Related m a b) :
    run ops out n a xs = run ops out n b ys := by
  induction c generalizing a b with
  | done h =>
    simp only [run]
    congr 1
    apply List.map_congr_left
    intro f hf
    have clear := List.all_eq_true.mp h f hf
    simp only [Option.isNone_iff_eq_none] at clear
    rw [r.eq clear]
  | op hi hj _ ih =>
    simp only [run, step, r.eq hi, r.eq hj]
    exact congrArg (Option.bind _) (funext fun v => ih (r.same v))
  | full hi _ ih =>
    simp only [run, step, r.eq hi, Option.bind_some]
    exact ih (r.same _)
  | limit hi _ ih =>
    simp only [run, step, r.eq hi, Option.bind_some]
    apply ih
    intro j
    rename_i _ n' _ _ _ _ _ _
    by_cases h : j = n'
    · subst j; simp [put, limited]
    · simpa [put, h] using r j
  | take hi _ ih =>
    simp only [run, step, r.take hi]
    exact congrArg (Option.bind _) (funext fun v => ih (r.same v))

theorem equivalent (cert : Cert out 1 (fun _ => none) xs ys) (ops : Ops) (s : Store) :
    run ops out 1 s xs = run ops out 1 s ys :=
  sound ops cert (fun _ => rfl)

-- The optimized node selects a rule. Check the entire reference node,
-- including both opaque operands, before continuing with the updated mask.
def check (out : Fields) (n : Nat) (m : Mask) : List Node → List Node → Bool
  | [], [] => out.all fun f => (m f.2).isNone
  | x :: as, .op t i j :: bs =>
    decide (x = .op t i j) && (m i).isNone && (m j).isNone && check out (n+1) m as bs
  | x :: as, .full p i :: bs =>
    decide (x = .full p i) && (m i).isNone && check out (n+1) m as bs
  | x :: as, .limit p i k :: bs =>
    decide (x = .full p i) && (m i).isNone && check out (n+1) (put m n (some k)) as bs
  | x :: as, .take i k :: bs =>
    decide (x = .take i k) && decide (m i = none ∨ m i = some k) && check out (n+1) m as bs
  | _, _ => false

theorem check_cert (h : check out n m xs ys = true) : Cert out n m xs ys := by
  induction xs generalizing n m ys with
  | nil =>
    cases ys with
    | nil => exact .done h
    | cons => simp [check] at h
  | cons x xs ih =>
    cases ys with
    | nil => simp [check] at h
    | cons y ys =>
      cases y <;> simp only [check, Bool.and_eq_true, decide_eq_true_eq,
        Option.isNone_iff_eq_none] at h
      · obtain ⟨⟨rfl, hi⟩, tail⟩ := h
        exact .full hi (ih tail)
      · obtain ⟨⟨rfl, hi⟩, tail⟩ := h
        exact .limit hi (ih tail)
      · obtain ⟨⟨rfl, hi⟩, tail⟩ := h
        exact .take hi (ih tail)
      · obtain ⟨⟨⟨rfl, hi⟩, hj⟩, tail⟩ := h
        exact .op hi hj (ih tail)

theorem check_complete (c : Cert out n m xs ys) : check out n m xs ys = true := by
  induction c with
  | done h => exact h
  | op hi hj _ ih => simp [check, hi, hj, ih]
  | full hi _ ih | limit hi _ ih => simp [check, hi, ih]
  | take hi _ ih => simp [check, hi, ih]

theorem checked (ops : Ops) (s : Store) (h : check out 1 (fun _ => none) xs ys = true) :
    run ops out 1 s xs = run ops out 1 s ys :=
  equivalent (check_cert h) ops s

-- The selection fragment uses exactly one opaque operation: frequencies.
-- All other tags fail, so a successful run cannot hide an unsupported step.
def selectionOps : Ops
  | 0, .vec input, _ => some (.rows (frequencyRows input))
  | _, _, _ => none

def initial (input : List Int) : Store :=
  fun i => if i = 0 then .vec input else .other 0

theorem advance {node : Node} {v : Value} {answer : List (List Nat × Value)}
    (ok : step selectionOps a node = some v)
    (rest : run selectionOps out (n+1) (put a n v) xs = some answer) :
    run selectionOps out n a (node :: xs) = some answer := by
  rw [run, ok]
  exact rest

theorem observed {k : Nat} {source result : List Int}
    (ok : strict k source = some result) :
    observe k (.vec source) = some (.vec result) := by
  simp [observe, ok]

theorem keys {d : Bool} {input : List Int} {rows : List Row} {k : Nat}
    (ranked : Flow.Ranked d input rows) (h : k ≤ (firstKeys input).length) :
    let result := (rows.map Prod.fst).take k
    strict k (rows.map Prod.fst) = some result ∧
      result.length = k ∧ FrequencyResult d input result := by
  simpa [strict, strictKeys, List.map_take] using Flow.takeKeys ranked h

theorem nested {k cap : Nat} {source : List Int} (fit : k ≤ cap)
    (large : strict cap source = some (source.take cap))
    (small : strict k source = some (source.take k)) :
    strict k (source.take cap) = some (source.take k) := by
  have enough : cap ≤ source.length := by
    by_cases h : cap ≤ source.length
    · exact h
    · simp [strict, h] at large
  have eq := projectPrefix fit enough
  rw [large, small] at eq
  exact eq

namespace Selection

inductive Domain where
  | input | positives | distinct
  deriving DecidableEq

def base (filtered : Bool) (xs : List Int) := if filtered then xs.filter positive else xs

def available (xs : List Int) : Domain → Nat
  | .input => xs.length
  | .positives => xs.countP positive
  | .distinct => (firstKeys xs).length

abbrev Bounds := List (Domain × Nat)
def Admitted (bs : Bounds) (xs : List Int) :=
  ∀ b ∈ bs, b.2 ≤ available xs b.1

def enough (bs : Bounds) (d : Domain) (k : Nat) :=
  bs.any fun b => decide (b.1 = d ∧ k ≤ b.2)

inductive Goal where
  | pick (filtered largest desc : Bool)
  | frequency (most : Bool)
  deriving DecidableEq

def Holds (xs ys : List Int) (k : Nat) : Goal → Prop
  | .pick f l d => Flow.Pick (base f xs) ys k l d
  | .frequency d => ys.length = k ∧ FrequencyResult d xs ys

-- A prefix retains a witness for every shorter strict take. Presentation
-- changes keep the selected set but discard this projection guarantee.
inductive Fact where
  | unknown
  | pool (filtered : Bool) (order : Option Bool)
  | table
  | ranked (d : Bool)
  | prefixOf (k : Nat) (g : Goal)
  | presented (k : Nat) (g : Goal)

def Prefix (xs ys : List Int) (cap : Nat) (g : Goal) :=
  ∃ zs : List Int, ys = zs.take cap ∧ ∀ k ≤ cap,
    strict k zs = some (zs.take k) ∧ Holds xs (zs.take k) k g

def Valid (xs : List Int) : Fact → Value → Prop
  | .unknown, _ => True
  | .pool f o, .vec ys => Flow.Pool (base f xs) ys o
  | .table, .rows rs => Flow.Table xs rs
  | .ranked d, .vec ys => ∃ rs, ys = rs.map Prod.fst ∧ Flow.Ranked d xs rs
  | .prefixOf k g, .vec ys => Prefix xs ys k g
  | .presented k g, .vec ys => Holds xs ys k g
  | _, _ => False

variable {input ys : List Int} {bs : Bounds} {f : Fact} {v : Value} {k : Nat} {g : Goal}

theorem bound {d : Domain} (a : Admitted bs input) (h : enough bs d k = true) :
    k ≤ available input d := by
  obtain ⟨b, mem, ok⟩ := List.any_eq_true.mp h
  obtain ⟨rfl, le⟩ := of_decide_eq_true ok
  exact Nat.le_trans le (a b mem)

theorem Prefix.holds (p : Prefix input ys k g) : Holds input ys k g := by
  obtain ⟨_, rfl, h⟩ := p
  exact (h k (Nat.le_refl k)).2

def domain (f : Bool) : Domain := if f then .positives else .input

def select (bs : Bounds) (k : Nat) : Fact → Option Fact
  | .pool f (some d) =>
    if enough bs (domain f) k then some (.prefixOf k (.pick f d d)) else none
  | .ranked d =>
    if enough bs .distinct k then some (.prefixOf k (.frequency d)) else none
  | .prefixOf cap goal => if k ≤ cap then some (.prefixOf k goal) else none
  | _ => none

theorem select_valid {result : Fact} (a : Admitted bs input) (p : Valid input f v)
    (h : select bs k f = some result) :
    ∃ w, observe k v = some w ∧ Valid input result w := by
  unfold select at h
  split at h <;> try contradiction
  · rename_i filtered d
    split at h <;> try contradiction
    rename_i ok
    cases h
    cases v <;> try exact False.elim p
    rename_i zs
    have b : k ≤ (base filtered input).length := by
      have le := bound a ok
      cases filtered <;> simpa [domain, available, base, List.countP_eq_length_filter] using le
    change Flow.Pool (base filtered input) zs (some d) at p
    refine ⟨.vec (zs.take k), observed (Flow.take p b).1, ?_⟩
    exact ⟨zs, rfl, fun j hj => Flow.take p (Nat.le_trans hj b)⟩
  · split at h <;> try contradiction
    rename_i ok
    cases h
    cases v <;> try exact False.elim p
    obtain ⟨rs, rfl, ranked⟩ := p
    have b := bound a ok
    refine ⟨_, observed (keys ranked b).1, ?_⟩
    exact ⟨_, rfl, fun j hj => keys ranked (Nat.le_trans hj b)⟩
  · split at h <;> try contradiction
    rename_i fit
    cases h
    cases v <;> try exact False.elim p
    obtain ⟨zs, rfl, all⟩ := p
    refine ⟨_, observed (nested fit (all _ (Nat.le_refl _)).1 (all _ fit).1), ?_⟩
    exact ⟨zs, rfl, fun j hj => all j (Nat.le_trans hj fit)⟩

def view : Fact → Fact
  | .prefixOf k goal => .presented k goal
  | other => other

theorem view_valid (p : Valid input f v) : Valid input (view f) v := by
  cases f <;> try exact p
  cases v <;> try exact False.elim p
  exact Prefix.holds p

def transform : Producer → Fact → Option Fact
  | .sort, .pool f _ => some (.pool f (some false))
  | .rev, .pool f o => some (.pool f (o.map Bool.not))
  | .pos, .pool false o => some (.pool true o)
  | .keys d, .table => some (.ranked d)
  | .sort, .presented k (.pick f l _) => some (.presented k (.pick f l false))
  | .rev, .presented k (.pick f l d) => some (.presented k (.pick f l (!d)))
  | _, _ => none

theorem transform_valid {op : Producer} {result : Fact}
    (p : Valid input f v) (h : transform op f = some result) :
    Valid input result (produce none op v) := by
  unfold transform at h
  split at h <;> cases h <;> cases v <;> try exact False.elim p
  · exact Flow.sort p
  · exact Flow.reverse p
  · exact Flow.filter (base := input) p
  · exact ⟨_, rfl, Flow.rankKeys _ p⟩
  · exact Flow.sortPick p
  · exact Flow.reversePick p

abbrev Facts := Nat → Fact
def infer (bs : Bounds) (facts : Facts) : Node → Option Fact
  | .op 0 0 0 => some .table
  | .full op i => transform op (view (facts i))
  | .take i j => select bs j (facts i)
  | _ => none

variable {facts : Facts} {s : Store}

def Consistent (input : List Int) (facts : Facts) (s : Store) :=
  s 0 = .vec input ∧ ∀ i, Valid input (facts i) (s i)

theorem infer_valid {node : Node} (a : Admitted bs input) (r : Consistent input facts s)
    (h : infer bs facts node = some f) :
    ∃ w, step selectionOps s node = some w ∧ Valid input f w := by
  unfold infer at h
  split at h
  · cases h
    simp only [step, r.1, selectionOps]
    exact ⟨_, rfl, Flow.frequencies input⟩
  · exact ⟨_, rfl, transform_valid (view_valid (r.2 _)) h⟩
  · exact select_valid a (r.2 _) h
  · contradiction

theorem Consistent.next (r : Consistent input facts s) (p : Valid input f v) :
    Consistent input (put facts (n+1) f) (put s (n+1) v) := by
  refine ⟨by simp [put, r.1], ?_⟩
  intro j
  by_cases h : j = n+1
  · simpa [put, h] using p
  · simpa [put, h] using r.2 j

abbrev Goals := List (List Nat × Nat × Goal)
abbrev Record := List (List Nat × Value)

-- The specification talks only about returned values, independently of
-- the abstract facts or proof strategy used to establish it.
def Meets (input : List Int) : Goals → Record → Prop
  | [], [] => True
  | (name, k, goal) :: gs, (label, .vec ys) :: vs =>
    name = label ∧ Holds input ys k goal ∧ Meets input gs vs
  | _, _ => False

def outputs (facts : Facts) : Goals → Fields → Bool
  | [], [] => true
  | (name, k, goal) :: gs, (label, i) :: fs =>
    match view (facts i) with
    | .presented j actual => decide (name = label ∧ k = j ∧ goal = actual) && outputs facts gs fs
    | _ => false
  | _, _ => false

theorem outputs_valid {gs : Goals} (r : Consistent input facts s)
    (h : outputs facts gs out = true) :
    Meets input gs (out.map fun field => (field.1, s field.2)) := by
  induction gs generalizing out with
  | nil => cases out <;> simp_all [outputs, Meets]
  | cons g gs ih =>
    rcases g with ⟨name,k,goal⟩
    cases out with
    | nil => contradiction
    | cons field fs =>
      rcases field with ⟨label,i⟩
      rw [outputs] at h
      have p := view_valid (r.2 i)
      split at h <;> try contradiction
      rename_i j actual eq
      rw [eq] at p
      obtain ⟨same, tail⟩ := Bool.and_eq_true _ _ |>.mp h
      obtain ⟨rfl,rfl,rfl⟩ := of_decide_eq_true same
      cases e : s i <;> rw [e] at p <;> try exact False.elim p
      simp only [List.map_cons, e, Meets]
      exact ⟨True.intro,p,ih tail⟩

def verify (bs : Bounds) (gs : Goals) (out : Fields) (n : Nat) (facts : Facts) :
    List Node → Bool
  | [] => outputs facts gs out
  | node :: rest =>
    match infer bs facts node with
    | some fact => verify bs gs out (n+1) (put facts (n+1) fact) rest
    | none => false

theorem verify_valid {gs : Goals} (a : Admitted bs input) (r : Consistent input facts s)
    (h : verify bs gs out n facts xs = true) :
    ∃ answer, run selectionOps out (n+1) s xs = some answer ∧ Meets input gs answer := by
  induction xs generalizing n facts s with
  | nil => exact ⟨_, rfl, outputs_valid r h⟩
  | cons node rest ih =>
    rw [verify] at h
    split at h <;> try contradiction
    rename_i fact eq
    obtain ⟨v, ok, p⟩ := infer_valid a r eq
    obtain ⟨answer, result, goals⟩ := ih (r.next p) h
    exact ⟨answer, advance ok result, goals⟩

def start : Facts := fun i => if i = 0 then .pool false none else .unknown

def Certified (bs : Bounds) (gs : Goals) (out : Fields) (nodes : List Node) : Prop :=
  ∀ input, Admitted bs input → ∃ answer,
    run selectionOps out 1 (initial input) nodes = some answer ∧ Meets input gs answer

theorem certified {gs : Goals} {ys : List Node}
    (equiv : ∀ ops store, run ops out 1 store xs = run ops out 1 store ys)
    (ok : verify bs gs out 0 start xs = true) : Certified bs gs out ys := by
  intro input a
  have r : Consistent input start (initial input) := by
    refine ⟨rfl, ?_⟩
    intro i
    cases i with
    | zero => exact Flow.start input
    | succ => exact True.intro
  rw [← equiv]
  exact verify_valid a r ok

end Selection

namespace Pair

-- Symbolic values remove slot numbering. Every executed node also leaves a
-- success obligation, even if no output ultimately depends on its value.
inductive Term where
  | read (i : Nat)
  | make (cap : Option Nat) (p : Producer) (x : Term)
  | take (k : Nat) (x : Term)
  | call (t : Nat) (x y : Term)
  deriving DecidableEq

abbrev Symbols := Nat → Term
abbrev Summary := List Term × List (List Nat × Term)

def eval (o : Ops) (s : Store) : Term → Option Value
  | .read i => some (s i)
  | .make c p x => (eval o s x).map (produce c p)
  | .take k x => (eval o s x).bind (observe k)
  | .call t x y => do o t (← eval o s x) (← eval o s y)

def project (k : Nat) (x : Term) : Term :=
  match x with
  | .take m y => if k ≤ m then .take k y else .take k x
  | _ => .take k x

def expr (a : Symbols) : Node → Term
  | .full p i => .make none p (a i)
  | .limit p i k => .make (some k) p (a i)
  | .take i k => project k (a i)
  | .op t i j => .call t (a i) (a j)

def trace (out : Fields) (n : Nat) (a : Symbols) : List Node → Summary
  | [] => ([], out.map fun f => (f.1, a f.2))
  | x :: rest =>
    let e := expr a x
    let r := trace out (n+1) (put a n e) rest
    (e :: r.1, r.2)

variable (o : Ops) (s : Store)

theorem projection {x : Term} {v : Value} (h : eval o s x = some v) (k : Nat) :
    eval o s (project k x) = observe k v := by
  cases x <;> try exact (congrArg (fun z => z.bind (observe k)) h)
  case take m y =>
    simp only [project]
    split
    · rename_i fit
      simp only [eval] at h ⊢
      cases e : eval o s y with
      | none => simp [e] at h
      | some w =>
        cases w <;> simp [e, observe, strict] at h
        case vec xs =>
          rcases h with ⟨enough, rfl⟩
          simp [observe, strict, enough, fit, Nat.le_trans fit enough, List.take_take,
            Nat.min_eq_left fit]
    · exact (congrArg (fun z => z.bind (observe k)) h)

theorem step_eq {a : Symbols} {b : Store} (h : ∀ i, eval o s (a i) = some (b i))
    (x : Node) : eval o s (expr a x) = step o b x := by
  cases x with
  | take i k => exact projection o s (h i) k
  | _ => simp [expr, eval, h, step]

def result (r : Summary) : Option (List (List Nat × Value)) :=
  if r.1.all (fun e => (eval o s e).isSome) then
    some (r.2.map fun f => (f.1, (eval o s f.2).getD (.other 0)))
  else none

theorem correct (out : Fields) (xs : List Node) (n : Nat) (a : Symbols) (b : Store)
    (h : ∀ i, eval o s (a i) = some (b i)) :
    run o out n b xs = result o s (trace out n a xs) := by
  induction xs generalizing n a b with
  | nil => simp [run, result, trace, List.map_map, Function.comp_def, h]
  | cons x xs ih =>
    simp only [run, result, trace, List.all_cons, step_eq o s h]
    cases he : step o b x with
    | none => simp
    | some v =>
      have next : ∀ i, eval o s (put a n (expr a x) i) = some (put b n v i) := by
        intro i
        by_cases hi : i = n <;> simp [put, hi, step_eq o s h, he, h]
      simpa [result] using ih (n+1) _ _ next

-- A larger strict take entails every smaller one from the same source.
def covers (a b : Term) : Bool :=
  match a, b with
  | .take m x, .take k y => decide (x = y ∧ k ≤ m)
  | _, _ => decide (a = b)

theorem weaker {a b : Term} (c : covers a b = true) (ok : (eval o s a).isSome = true) :
    (eval o s b).isSome = true := by
  unfold covers at c
  split at c
  · rename_i m x k y
    obtain ⟨rfl, fit⟩ := of_decide_eq_true c
    simp only [eval] at ok ⊢
    cases e : eval o s x with
    | none => simp [e] at ok
    | some v =>
      cases v <;> simp [e, observe, strict] at ok
      simp [observe, strict, Nat.le_trans fit ok]
  · exact of_decide_eq_true c ▸ ok

def implies (xs ys : List Term) := ys.all fun y => xs.any fun x => covers x y

theorem transfer {xs ys : List Term} (h : implies xs ys = true)
    (ok : xs.all (fun e => (eval o s e).isSome) = true) :
    ys.all (fun e => (eval o s e).isSome) = true := by
  apply List.all_eq_true.mpr
  intro y hy
  obtain ⟨x, hx, c⟩ := List.any_eq_true.mp (List.all_eq_true.mp h y hy)
  exact weaker o s c (List.all_eq_true.mp ok x hx)

def agree (a b : Summary) :=
  decide (a.2 = b.2) && implies a.1 b.1 && implies b.1 a.1

theorem same {a b : Summary} (h : agree a b = true) : result o s a = result o s b := by
  simp only [agree, Bool.and_eq_true, decide_eq_true_eq] at h
  have iff := Iff.intro (transfer o s h.1.2) (transfer o s h.2)
  unfold result
  simp only [h.1.1, iff]

theorem checked {left right : Fields} {l l' r r' : List Node} (o : Ops) (s : Store)
    (hl : check left 1 (fun _ => none) l l' = true)
    (hr : check right 1 (fun _ => none) r r' = true)
    (h : agree (trace left 1 Term.read l) (trace right 1 Term.read r) = true) :
    run o left 1 s l' = run o right 1 s r' := by
  rw [← Graph.checked o s hl, ← Graph.checked o s hr,
    correct o s left l 1 Term.read s (fun _ => rfl),
    correct o s right r 1 Term.read s (fun _ => rfl)]
  exact same o s h

end Pair

namespace Report
open Pair

inductive Goal where
  | count | sum | product | energy | mean | variance | distance

abbrev Goals := List (List Nat × Goal)

def checkedInt (x : Int) : Option Int :=
  if -9223372036854775808 ≤ x ∧ x ≤ 9223372036854775807 then some x else none

-- Store the binary64 representation, preserving signed zero. Use Lean's
-- primitive Float operations in source order; no algebraic reassociation.
def unpack (n : Nat) : Float := Float.ofBits (UInt64.ofNat n)
def pack (x : Float) : Option Nat := if x.isFinite then some x.toBits.toNat else none
def cast (x : Int) : Float := (Int64.ofInt x).toFloat

def divide (x : Float) (n : Int) : Option Value :=
  if n == 0 then none else (pack (x / cast n)).map Value.real

namespace Distance

def first (c : Int) (xs : List Int) := (xs.map fun x => x - c).sum
def second (c : Int) (xs : List Int) := (xs.map fun x => (x - c) * (x - c)).sum
def rows (xs ys : List Int) := (xs.map fun x => second x ys).sum

theorem expand (x c : Int) (ys : List Int) :
    second x ys = second c ys - 2 * (x-c) * first c ys + ys.length * (x-c) * (x-c) := by
  induction ys with
  | nil => simp [second, first]
  | cons y ys ih => simp [second, first] at *; grind

theorem separate (c : Int) (xs ys : List Int) :
    rows xs ys = xs.length * second c ys - 2 * first c xs * first c ys +
      ys.length * second c xs := by
  induction xs with
  | nil => simp [rows, second, first]
  | cons x xs ih =>
    have h := expand x c ys
    simp [rows, second, first] at *
    grind

theorem identity (c : Int) (xs : List Int) :
    rows xs xs = 2 * (xs.length * second c xs - first c xs * first c xs) := by
  rw [separate c]; grind

theorem nonneg (xs ys : List Int) : 0 ≤ rows xs ys := by
  induction xs with
  | nil => simp [rows]
  | cons x xs ih =>
    have h : 0 ≤ second x ys := by
      clear ih
      induction ys with
      | nil => simp [second]
      | cons y ys ih =>
        simp [second] at *
        apply Int.add_nonneg _ ih
        by_cases h : 0 ≤ y - x
        · exact Int.mul_nonneg h h
        · rw [← Int.neg_mul_neg]
          exact Int.mul_nonneg (by omega) (by omega)
    exact Int.add_nonneg h ih

-- Centering on the first element makes the energy one whole row.
-- Rejecting as soon as it exceeds the limit cannot lose a valid answer.
def linear (xs : List Int) : Option Int :=
  let c := xs.headD 0
  let q := second c xs
  if q > 9223372036854775807 then none
  else checkedInt (2 * (xs.length * q - first c xs * first c xs))

theorem correct (xs : List Int) : linear xs = checkedInt (rows xs xs) := by
  have bound : second (xs.headD 0) xs ≤ rows xs xs := by
    cases xs with
    | nil => simp [second, rows]
    | cons x xs =>
      change second x (x::xs) ≤ second x (x::xs) + rows xs (x::xs)
      have := nonneg xs (x::xs)
      omega
  simp only [linear, ← identity]
  split
  · unfold checkedInt; rw [ite_eq_right (by omega)]
  · rfl

-- The reference loop checks every subtraction, square and partial sum.
def step (s d : Int) : Option Int := do
  let t ← checkedInt d
  let q ← checkedInt (t*t)
  checkedInt (s+q)

theorem squareBounds (d : Int) : 0 ≤ d*d ∧ d ≤ d*d ∧ -d ≤ d*d := by
  by_cases h : d = 0
  · simp [h]
  by_cases hp : 0 < d
  · have := Int.mul_le_mul_of_nonneg_left (show 1 ≤ d by omega) (show 0 ≤ d by omega)
    omega
  · have := Int.mul_le_mul_of_nonneg_left (show 1 ≤ -d by omega) (show 0 ≤ -d by omega)
    rw [Int.neg_mul_neg] at this
    omega

def squares (ds : List Int) := (ds.map fun d => d*d).sum

theorem squaresNonneg (ds : List Int) : 0 ≤ squares ds := by
  induction ds with
  | nil => simp [squares]
  | cons d ds ih => exact Int.add_nonneg (squareBounds d).1 ih

theorem loop (ds : List Int) (s : Int) (hs : 0 ≤ s) (hi : s ≤ 9223372036854775807) :
    ds.foldlM step s = checkedInt (s + squares ds) := by
  induction ds generalizing s with
  | nil => simp [squares, checkedInt]; omega
  | cons d ds ih =>
    have hd := squareBounds d
    have hn := squaresNonneg ds
    have add : squares (d::ds) = d*d + squares ds := rfl
    rw [List.foldlM_cons, add, ← Int.add_assoc]
    by_cases ok : s + d*d ≤ 9223372036854775807
    · have good : step s d = some (s+d*d) := by
        simp [step, checkedInt, show -9223372036854775808 ≤ d by omega,
          show d ≤ 9223372036854775807 by omega,
          show -9223372036854775808 ≤ d*d by omega,
          show d*d ≤ 9223372036854775807 by omega,
          show -9223372036854775808 ≤ s+d*d by omega, ok]
      rw [good]
      exact ih _ (by omega) ok
    · have bad : step s d = none := by
        unfold step checkedInt
        split <;> simp <;> omega
      rw [bad]
      unfold checkedInt
      rw [ite_eq_right (by omega)]
      rfl

def differences (xs ys : List Int) := xs.flatMap fun x => ys.map fun y => x-y

theorem total (xs ys : List Int) : squares (differences xs ys) = rows xs ys := by
  induction xs with
  | nil => simp [squares, differences, rows]
  | cons x xs ih =>
    have h : (fun y : Int => (x-y)*(x-y)) = (fun y => (y-x)*(y-x)) := by
      funext y; grind
    simp [squares, differences, rows, second, Function.comp_def, h] at *
    exact ih

def reference (xs : List Int) := (differences xs xs).foldlM step 0

theorem checked (xs : List Int) : linear xs = reference xs := by
  rw [correct, reference, loop _ _ (by omega) (by omega), total, Int.zero_add]

end Distance

def opsWith (distance : List Int → Option Int) : Ops
  | 8, .vec xs, _ => (distance xs).map Value.integer
  | 1, .vec xs, _ => (xs.foldlM (fun p x => checkedInt (p * x)) 1).map Value.integer
  | 2, .vec xs, _ => (xs.foldlM (fun s x => checkedInt (s + x)) 0).map Value.integer
  | 3, .vec xs, _ => (checkedInt xs.length).map Value.integer
  | 6, .vec xs, .vec ys =>
    if xs.length = ys.length then
      ((xs.zip ys).mapM fun (x,y) => checkedInt (x * y)).map Value.vec
    else none
  | 7, .integer s, .integer n => divide (cast s) n
  | 5, .vec xs, .real m => (xs.mapM fun x => pack (cast x - unpack m)).map Value.reals
  | 6, .reals xs, .reals ys =>
    if xs.length = ys.length then
      ((xs.zip ys).mapM fun (x,y) => pack (unpack x * unpack y)).map Value.reals
    else none
  | 2, .reals xs, _ =>
    (pack (xs.foldl (fun s x => s + unpack x) (-0.0 : Float))).map Value.real
  | 7, .real s, .integer n => divide (unpack s) n
  | _, _, _ => none

def ops := opsWith Distance.reference

def unary (t : Nat) (x : Term) := Term.call t x x
def formula : Goal → Term
  | .count => unary 3 (.read 0)
  | .sum => unary 2 (.read 0)
  | .product => unary 1 (.read 0)
  | .energy => unary 2 (unary 6 (.read 0))
  | .distance => unary 8 (.read 0)
  | .mean => .call 7 (unary 2 (.read 0)) (unary 3 (.read 0))
  | .variance =>
    let n := unary 3 (.read 0)
    let m := Term.call 7 (unary 2 (.read 0)) n
    let d := Term.call 5 (.read 0) m
    .call 7 (unary 2 (unary 6 d)) n

-- Generate the reference obligations from the requested formulas alone.
-- Include every subexpression that can fail; sharing does not affect them.
def needs : Term → List Term
  | .call t x y => .call t x y :: (needs x ++ needs y)
  | _ => []

def expected (gs : Goals) : Summary :=
  (gs.flatMap fun g => needs (formula g.2), gs.map fun g => (g.1, formula g.2))

def Certified (minLength : Nat) (gs : Goals) (out : Fields) (nodes : List Node) : Prop :=
  ∀ xs : List Int, minLength ≤ xs.length →
    run (opsWith Distance.linear) out 1 (initial xs) nodes =
      result ops (initial xs) (expected gs)

theorem certified {out : Fields} {xs ys : List Node} {gs : Goals} (minLength : Nat)
    (eq : ∀ o s, run o out 1 s xs = run o out 1 s ys)
    (h : agree (trace out 1 Term.read xs) (expected gs) = true) :
    Certified minLength gs out ys := by
  intro input _
  have fast : opsWith Distance.linear = ops := congrArg opsWith (funext Distance.checked)
  rw [fast, ← eq, Pair.correct ops _ out xs 1 Term.read _ (fun _ => rfl)]
  exact same _ _ h

end Report

namespace Quantile

def below (v x : Int) := decide (x < v)
def above (v x : Int) := decide (v < x)

-- The specification mentions neither sorting nor indexing.
def Holds (p q : Nat) (upper : Bool) (xs : List Int) (v : Int) : Prop :=
  v ∈ xs ∧
  xs.countP (below v) * q + (if upper then 0 else 1) ≤ p * xs.length ∧
  xs.countP (above v) * q + (if upper then 1 else 0) ≤ (q-p) * xs.length

theorem cover (a b : Int) (h : a < b) (xs : List Int) :
    xs.length ≤ xs.countP (above a) + xs.countP (below b) := by
  induction xs with
  | nil => simp
  | cons x xs ih => simp [List.countP_cons, above, below] at *; split <;> split <;> omega

theorem unique (p q : Nat) (hp : p < q) (u : Bool) (xs : List Int)
    (a b : Int) (ha : Holds p q u xs a) (hb : Holds p q u xs b) : a = b := by
  have stop : ∀ x y, Holds p q u xs x → Holds p q u xs y → ¬ x < y := by
    intro x y hx hy lt
    have h := Nat.mul_le_mul_right q (cover x y lt xs)
    rw [Nat.add_mul, Nat.mul_comm xs.length] at h
    have eq : (q-p)*xs.length + p*xs.length = q*xs.length := by
      rw [← Nat.add_mul, Nat.sub_add_cancel (Nat.le_of_lt hp)]
    have := hx.2.2
    have := hy.2.1
    cases u <;> simp_all only [Bool.false_eq_true, ↓reduceIte] <;> omega
  exact Int.le_antisymm (Int.le_of_not_gt (stop b a hb ha)) (Int.le_of_not_gt (stop a b ha hb))

def index (p q : Nat) (u : Bool) (n : Nat) := (p*n - (if u then 0 else 1)) / q

theorem ranked (p q : Nat) (u : Bool) (hp : 0 < p) (hq : p < q)
    (xs : List Int) (hn : 0 < xs.length) :
    ∃ v, (xs.mergeSort ascending)[index p q u xs.length]? = some v ∧ Holds p q u xs v := by
  let ys := xs.mergeSort ascending
  have perm : ys.Perm xs := List.mergeSort_perm _ _
  have ord : ys.Pairwise (· ≤ ·) := by
    have tr : ∀ a b c, ascending a b → ascending b c → ascending a c := by
      simp [ascending]; intros; omega
    have tot : ∀ a b, (ascending a b || ascending b a) = true := by
      simp [ascending]; intros; omega
    simpa [ascending] using List.pairwise_mergeSort tr tot xs
  let k := index p q u xs.length
  have small := Nat.mul_lt_mul_of_pos_right hq hn
  have pos := Nat.mul_pos hp hn
  have hk : k < ys.length := by
    rw [perm.length_eq]
    unfold k index
    apply (Nat.div_lt_iff_lt_mul (by omega)).mpr
    rw [Nat.mul_comm xs.length]; omega
  let v := ys[k]
  refine ⟨v, List.getElem?_eq_getElem hk, perm.mem_iff.mp (List.getElem_mem hk), ?_⟩
  have cut : ys.take k ++ v :: ys.drop (k+1) = ys := by
    rw [← List.drop_eq_getElem_cons hk, List.take_append_drop]
  have sorted := cut.symm ▸ ord -- split at the candidate
  rw [List.pairwise_append, List.pairwise_cons] at sorted
  have left : (ys.take k).countP (above v) = 0 := by
    apply List.countP_eq_zero.mpr
    intro x hx
    have := sorted.2.2 x hx v (by simp)
    simp [above]; omega
  have right : (ys.drop (k+1)).countP (below v) = 0 := by
    apply List.countP_eq_zero.mpr
    intro x hx
    have := sorted.2.1.1 x hx
    simp [below]; omega
  have lo : xs.countP (below v) ≤ k := by
    rw [← perm.countP_eq, ← cut, List.countP_append, List.countP_cons, right]
    simpa [below, List.length_take, Nat.min_eq_left (Nat.le_of_lt hk)] using
      (List.countP_le_length (l := ys.take k) (p := below v))
  have hi : xs.countP (above v) ≤ xs.length - (k+1) := by
    rw [← perm.countP_eq, ← cut, List.countP_append, List.countP_cons, left]
    simpa [above, perm.length_eq] using
      (List.countP_le_length (l := ys.drop (k+1)) (p := above v))
  have low := Nat.mul_le_mul_right q lo
  have high := Nat.mul_le_mul_right q hi
  rw [Nat.sub_mul, Nat.mul_comm xs.length, Nat.add_mul, Nat.one_mul] at high
  have floor : k*q ≤ p*xs.length - (if u then 0 else 1) := Nat.div_mul_le_self _ _
  have ceil : p*xs.length - (if u then 0 else 1) < (k+1)*q :=
    (Nat.div_lt_iff_lt_mul (by omega)).mp (Nat.lt_succ_self k)
  rw [Nat.add_mul, Nat.one_mul] at ceil
  rw [Nat.sub_mul]
  cases u <;> simp only [Bool.false_eq_true, ↓reduceIte] at floor ceil ⊢ <;> omega

def tag (p q : Nat) (u : Bool) := 16 + 2*(10*p+q) + (if u then 1 else 0)

def ops : Ops
  | t, .vec xs, _ =>
    let a := (t-16)/2
    ((xs.mergeSort ascending)[index (a/10) (a%10) (decide (t%2=1)) xs.length]?).map Value.integer
  | _, _, _ => none

def Certified (p q : Nat) (u : Bool) (out : Fields) (nodes : List Node) : Prop :=
  ∀ xs : List Int, 0 < xs.length →
    ∃ v, run ops out 1 (initial xs) nodes = some [("result".toUTF8.data.toList.map UInt8.toNat, .integer v)] ∧
      Holds p q u xs v ∧ ∀ w, Holds p q u xs w → v = w

theorem certified (p q : Nat) (u : Bool) (out : Fields) (nodes : List Node)
    (h : decide (0 < p ∧ p < q ∧ q < 10 ∧
      out = [([114,101,115,117,108,116],1)] ∧ nodes = [.op (tag p q u) 0 0]) = true) :
    Certified p q u out nodes := by
  obtain ⟨hp,hq,limit,rfl,rfl⟩ := of_decide_eq_true h
  intro xs hn
  obtain ⟨v,hv,ok⟩ := ranked p q u hp hq xs hn
  refine ⟨v, ?_, ok, fun w hw => unique p q hq u xs v w ok hw⟩
  have a : (tag p q u - 16)/2/10 = p := by unfold tag; split <;> omega
  have b : (tag p q u - 16)/2%10 = q := by unfold tag; split <;> omega
  have d : decide (tag p q u % 2 = 1) = u := by
    cases u <;> simp [tag] <;> omega
  have op : step ops (initial xs) (.op (tag p q u) 0 0) = some (.integer v) := by
    simp only [step, initial, ↓reduceIte, ops, a, b, d, hv]
    rfl
  rw [run, op]
  rfl

end Quantile
end Graph

end StableTop

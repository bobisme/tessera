-- Generated. The source fold, the discovered summary, and a proof that
-- merging the summaries of any two lists gives the answer for their append.
set_option linter.all false
set_option maxRecDepth 4000
set_option maxHeartbeats 4000000

macro "close_goal" : tactic =>
  `(tactic| first
    | omega
    | ((repeat' split) <;> omega)
    | grind
    | ((repeat' split) <;> simp_all <;> first | omega | grind))

/-- What the fold uses from one element. -/
structure X where
  f0_t27 : Bool
  f1_x : Int
  f3_fixed_s_0 : Int
  f4_element : Int
deriving Inhabited

/-- Starting values that are not literals. Nothing is known about them. -/
opaque seed : X

@[ext] structure Source where
  failed_0 : Bool
  failedAt_1 : Int

/-- The state the search worked on. -/
@[ext] structure S where
  failed_0 : Bool
  failedAt_1 : Int

@[ext] structure P where
  p0 : Bool
  p1 : Int

/-- One update of the source program. -/
def sourceStep (s : Source) (x : X) : Source :=
  { failed_0 := (!(x.f0_t27 && (decide (((x.f1_x + (-1) * x.f3_fixed_s_0 + (1) : Int)) ≤ 0)) && (!s.failed_0)))
    failedAt_1 := (((if ((!(x.f0_t27 && (decide (((x.f1_x + (-1) * x.f3_fixed_s_0 + (1) : Int)) ≤ 0)))) && (!s.failed_0)) = true then ((x.f4_element : Int)) else ((s.failedAt_1 : Int))) : Int)) }

def sourceStart : Source :=
  { failed_0 := false
    failedAt_1 := (((0) : Int)) }

def sourceAnswer (s : Source) : Source := s

def source (xs : List X) : Source := sourceAnswer (xs.foldl sourceStep sourceStart)

def step (s : S) (x : X) : S :=
  { failed_0 := (!(x.f0_t27 && (decide (((x.f1_x + (-1) * x.f3_fixed_s_0 + (1) : Int)) ≤ 0)) && (!s.failed_0)))
    failedAt_1 := (((if ((!(x.f0_t27 && (decide (((x.f1_x + (-1) * x.f3_fixed_s_0 + (1) : Int)) ≤ 0)))) && (!s.failed_0)) = true then ((x.f4_element : Int)) else ((s.failedAt_1 : Int))) : Int)) }

def start : S :=
  { failed_0 := false
    failedAt_1 := (((0) : Int)) }

def decode (s : S) : Source :=
  { failed_0 := s.failed_0
    failedAt_1 := ((s.failedAt_1 : Int)) }

def answer (s : S) : Source := sourceAnswer (decode s)

/-- True of every state the program reaches. -/
def Reached (s : S) : Prop :=
  True

theorem reached_start : Reached start := by
  simp only [Reached, start] <;> close_goal

theorem reached_step (s : S) (x : X) (h : Reached s) : Reached (step s x) := by
  simp only [Reached, step] at * <;> close_goal

theorem decode_start : decode start = sourceStart := by
  apply Source.ext <;> simp only [decode, start, sourceStart] <;> close_goal

theorem decode_step (s : S) (x : X) (h : Reached s) :
    decode (step s x) = sourceStep (decode s) x := by
  simp only [Reached] at h
  apply Source.ext <;> simp only [decode, step, sourceStep] <;> close_goal

theorem decode_fold (xs : List X) (s : S) (h : Reached s) :
    decode (xs.foldl step s) = xs.foldl sourceStep (decode s) := by
  induction xs generalizing s with
  | nil => rfl
  | cons x xs ih =>
    rw [List.foldl_cons, ih _ (reached_step s x h), decode_step s x h]; rfl

/-- The state leaving a chunk, from the state entering it. -/
def effect (p : P) (s : S) : S :=
  { failed_0 := (!((!s.failed_0) && (!p.p0)))
    failedAt_1 := (((if s.failed_0 = true then ((s.failedAt_1 : Int)) else (((if p.p0 = true then ((p.p1 : Int)) else ((s.failedAt_1 : Int))) : Int))) : Int)) }

def push (p : P) (x : X) : P :=
  { p0 := (!(x.f0_t27 && (decide (((x.f1_x + (-1) * x.f3_fixed_s_0 + (1) : Int)) ≤ 0)) && (!p.p0)))
    p1 := (((if p.p0 = true then ((p.p1 : Int)) else (((if (x.f0_t27 && (decide (((x.f1_x + (-1) * x.f3_fixed_s_0 + (1) : Int)) ≤ 0))) = true then ((p.p1 : Int)) else ((x.f4_element : Int))) : Int))) : Int)) }

def merge (l r : P) : P :=
  { p0 := (!((!l.p0) && (!r.p0)))
    p1 := (((if l.p0 = true then ((l.p1 : Int)) else (((if r.p0 = true then ((r.p1 : Int)) else ((l.p1 : Int))) : Int))) : Int)) }

/-- Facts about the kept flags that every operation preserves. -/
def Valid (p : P) : Prop :=
  True

def first (x : X) : P :=
  { p0 := false
    p1 := (((0) : Int)) }

theorem valid_first (x : X) : Valid (first x) := by
  simp only [Valid, first] <;> close_goal

theorem valid_push (p : P) (x : X) (h : Valid p) : Valid (push p x) := by
  simp only [Valid, push] at * <;> close_goal

theorem valid_merge (l r : P) (h : Valid l) (k : Valid r) : Valid (merge l r) := by
  simp only [Valid, merge] at * <;> close_goal

theorem push_step (p : P) (s : S) (x : X) (h : Valid p) :
    effect (push p x) s = step (effect p s) x := by
  simp only [Valid] at h
  apply S.ext <;> simp only [step, effect, push] <;> close_goal

theorem merge_step (l r : P) (s : S) (h : Valid l) (k : Valid r) :
    effect (merge l r) s = effect r (effect l s) := by
  simp only [Valid] at h k
  apply S.ext <;> simp only [effect, merge] <;> close_goal

def blank : P := first default

theorem blank_effect (s : S) : effect blank s = s := by
  apply S.ext <;> simp only [effect, blank, first] <;> close_goal

def summary (xs : List X) : P := xs.foldl push blank

theorem valid_fold (xs : List X) (p : P) (h : Valid p) : Valid (xs.foldl push p) := by
  induction xs generalizing p with
  | nil => exact h
  | cons x xs ih => exact ih _ (valid_push p x h)

theorem folds (xs : List X) (p : P) (s : S) (h : Valid p) :
    effect (xs.foldl push p) s = xs.foldl step (effect p s) := by
  induction xs generalizing p with
  | nil => rfl
  | cons x xs ih => rw [List.foldl_cons, ih _ (valid_push p x h), push_step p s x h]; rfl

theorem mergeable (a b : List X) :
    answer (effect (merge (summary a) (summary b)) start) = source (a ++ b) := by
  have ha := valid_fold a blank (valid_first default)
  have hb := valid_fold b blank (valid_first default)
  unfold source summary answer
  rw [← decode_start, ← decode_fold _ _ reached_start]
  rw [merge_step _ _ _ ha hb, folds a blank _ (valid_first default), folds b blank _ (valid_first default),
    blank_effect, blank_effect, List.foldl_append]

/-- Any number of chunks, merged in any grouping. -/
inductive Grouping where
  | chunk (xs : List X)
  | join (l r : Grouping)

def Grouping.input : Grouping → List X
  | .chunk xs => xs
  | .join l r => l.input ++ r.input

def Grouping.total : Grouping → P
  | .chunk xs => summary xs
  | .join l r => merge l.total r.total

theorem grouping_total (g : Grouping) :
    Valid g.total ∧ ∀ s, effect g.total s = g.input.foldl step s := by
  induction g with
  | chunk xs =>
    exact ⟨valid_fold xs blank (valid_first default), fun s => by
      rw [Grouping.total, summary, folds xs blank s (valid_first default), blank_effect]; rfl⟩
  | join l r ihl ihr =>
    obtain ⟨hl, el⟩ := ihl
    obtain ⟨hr, er⟩ := ihr
    refine ⟨valid_merge _ _ hl hr, fun s => ?_⟩
    rw [Grouping.total, merge_step _ _ _ hl hr, el, er, Grouping.input, List.foldl_append]

theorem any_grouping (g : Grouping) :
    answer (effect g.total start) = source g.input := by
  unfold source answer
  rw [(grouping_total g).2, decode_fold _ _ reached_start, decode_start]

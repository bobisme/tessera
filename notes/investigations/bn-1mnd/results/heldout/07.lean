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

@[ext] structure Source where
  s_positive : Bool
  s_negative : Bool
  s_crossings : Int

/-- The state the search worked on. -/
@[ext] structure S where
  s_positive : Bool
  s_negative : Bool
  s_crossings : Int

@[ext] structure P where
  p0 : Bool
  p1 : Bool
  p4 : Int
  p5 : Int
  p6 : Int
  p7 : Int

/-- One update of the source program. -/
def sourceStep (s : Source) (x : Int) : Source :=
  { s_positive := (if (decide (((x : Int)) = 0)) = true then s.s_positive else (!(decide (((x : Int)) ≤ 0))))
    s_negative := (if (decide (((x : Int)) = 0)) = true then s.s_negative else (decide (((x + (1) : Int)) ≤ 0)))
    s_crossings := ((s.s_crossings + (if ((!((decide (((x + (1) : Int)) ≤ 0)) && s.s_positive)) && (!(s.s_negative && (!(decide (((x : Int)) ≤ 0)))))) = true then (((-1) : Int)) else (((0) : Int))) + (1) : Int)) }

def sourceStart : Source :=
  { s_positive := false
    s_negative := false
    s_crossings := (((0) : Int)) }

def sourceAnswer (s : Source) : Int :=
  ((s.s_crossings : Int))

def source (xs : List Int) : Int := sourceAnswer (xs.foldl sourceStep sourceStart)

def step (s : S) (x : Int) : S :=
  { s_positive := (if (decide (((x : Int)) = 0)) = true then s.s_positive else (!(decide (((x : Int)) ≤ 0))))
    s_negative := (if (decide (((x : Int)) = 0)) = true then s.s_negative else (decide (((x + (1) : Int)) ≤ 0)))
    s_crossings := ((s.s_crossings + (if ((!((decide (((x + (1) : Int)) ≤ 0)) && s.s_positive)) && (!(s.s_negative && (!(decide (((x : Int)) ≤ 0)))))) = true then (((-1) : Int)) else (((0) : Int))) + (1) : Int)) }

def start : S :=
  { s_positive := false
    s_negative := false
    s_crossings := (((0) : Int)) }

def decode (s : S) : Source :=
  { s_positive := s.s_positive
    s_negative := s.s_negative
    s_crossings := ((s.s_crossings : Int)) }

def answer (s : S) : Int := sourceAnswer (decode s)

/-- True of every state the program reaches. -/
def Reached (s : S) : Prop :=
  True

theorem reached_start : Reached start := by
  simp only [Reached, start] <;> close_goal

theorem reached_step (s : S) (x : Int) (h : Reached s) : Reached (step s x) := by
  simp only [Reached, step] at * <;> close_goal

theorem decode_start : decode start = sourceStart := by
  apply Source.ext <;> simp only [decode, start, sourceStart] <;> close_goal

theorem decode_step (s : S) (x : Int) (h : Reached s) :
    decode (step s x) = sourceStep (decode s) x := by
  simp only [Reached] at h
  apply Source.ext <;> simp only [decode, step, sourceStep] <;> close_goal

theorem decode_fold (xs : List Int) (s : S) (h : Reached s) :
    decode (xs.foldl step s) = xs.foldl sourceStep (decode s) := by
  induction xs generalizing s with
  | nil => rfl
  | cons x xs ih =>
    rw [List.foldl_cons, ih _ (reached_step s x h), decode_step s x h]; rfl

/-- The state leaving a chunk, from the state entering it. -/
def effect (p : P) (s : S) : S :=
  { s_positive := (if s.s_positive = true then p.p0 else p.p1)
    s_negative := (if s.s_negative = true then (!p.p1) else (!p.p0))
    s_crossings := ((s.s_crossings + (if s.s_negative = true then (((if s.s_positive = true then ((p.p4 : Int)) else ((p.p5 : Int))) : Int)) else (((if s.s_positive = true then ((p.p6 : Int)) else ((p.p7 : Int))) : Int))) : Int)) }

def push (p : P) (x : Int) : P :=
  { p0 := (if p.p0 = true then (!((decide (((x : Int)) ≤ 0)) && (!(decide (((x : Int)) = 0))))) else ((!(decide (((x : Int)) ≤ 0))) && (!(decide (((x : Int)) = 0)))))
    p1 := (if p.p1 = true then (!((decide (((x : Int)) ≤ 0)) && (!(decide (((x : Int)) = 0))))) else ((!(decide (((x : Int)) ≤ 0))) && (!(decide (((x : Int)) = 0)))))
    p4 := ((p.p4 + (if p.p1 = true then (((if p.p0 = true then (((if (decide (((x + (1) : Int)) ≤ 0)) = true then (((1) : Int)) else (((0) : Int))) : Int)) else (((0) : Int))) + (-1) : Int)) else (((if p.p0 = true then (((if ((!(decide (((x + (1) : Int)) ≤ 0))) && (decide (((x : Int)) ≤ 0))) = true then (((-1) : Int)) else (((0) : Int))) : Int)) else (((if (decide (((x : Int)) ≤ 0)) = true then (((-1) : Int)) else (((0) : Int))) : Int))) : Int))) + (1) : Int))
    p5 := ((p.p5 + (if p.p1 = true then (((if (decide (((x + (1) : Int)) ≤ 0)) = true then (((1) : Int)) else (((0) : Int))) + (-1) : Int)) else (((if (decide (((x : Int)) ≤ 0)) = true then (((-1) : Int)) else (((0) : Int))) : Int))) + (1) : Int))
    p6 := ((p.p6 + (if p.p0 = true then (((if (decide (((x + (1) : Int)) ≤ 0)) = true then (((1) : Int)) else (((0) : Int))) + (-1) : Int)) else (((if (decide (((x : Int)) ≤ 0)) = true then (((-1) : Int)) else (((0) : Int))) : Int))) + (1) : Int))
    p7 := ((p.p7 + (if p.p0 = true then (((if p.p1 = true then (((if (decide (((x + (1) : Int)) ≤ 0)) = true then (((1) : Int)) else (((0) : Int))) : Int)) else (((0) : Int))) + (-1) : Int)) else (((if p.p1 = true then (((if ((!(decide (((x + (1) : Int)) ≤ 0))) && (decide (((x : Int)) ≤ 0))) = true then (((-1) : Int)) else (((0) : Int))) : Int)) else (((if (decide (((x : Int)) ≤ 0)) = true then (((-1) : Int)) else (((0) : Int))) : Int))) : Int))) + (1) : Int)) }

def merge (l r : P) : P :=
  { p0 := (if l.p0 = true then r.p0 else r.p1)
    p1 := (if l.p1 = true then r.p0 else r.p1)
    p4 := ((l.p4 + (if l.p1 = true then (((if l.p0 = true then ((r.p6 : Int)) else ((r.p7 : Int))) : Int)) else (((if l.p0 = true then ((r.p4 : Int)) else ((r.p5 : Int))) : Int))) : Int))
    p5 := ((l.p5 + (if l.p1 = true then ((r.p6 : Int)) else ((r.p5 : Int))) : Int))
    p6 := ((l.p6 + (if l.p0 = true then ((r.p6 : Int)) else ((r.p5 : Int))) : Int))
    p7 := ((l.p7 + (if l.p0 = true then (((if l.p1 = true then ((r.p6 : Int)) else ((r.p7 : Int))) : Int)) else (((if l.p1 = true then ((r.p4 : Int)) else ((r.p5 : Int))) : Int))) : Int)) }

/-- Facts about the kept flags that every operation preserves. -/
def Valid (p : P) : Prop :=
  (!(p.p1 && (!p.p0))) = true

def first (x : Int) : P :=
  { p0 := true
    p1 := false
    p4 := (((0) : Int))
    p5 := (((0) : Int))
    p6 := (((0) : Int))
    p7 := (((0) : Int)) }

theorem valid_first (x : Int) : Valid (first x) := by
  simp only [Valid, first] <;> close_goal

theorem valid_push (p : P) (x : Int) (h : Valid p) : Valid (push p x) := by
  simp only [Valid, push] at * <;> close_goal

theorem valid_merge (l r : P) (h : Valid l) (k : Valid r) : Valid (merge l r) := by
  simp only [Valid, merge] at * <;> close_goal

theorem push_step (p : P) (s : S) (x : Int) (h : Valid p) :
    effect (push p x) s = step (effect p s) x := by
  simp only [Valid] at h
  apply S.ext <;> simp only [step, effect, push] <;> close_goal

theorem merge_step (l r : P) (s : S) (h : Valid l) (k : Valid r) :
    effect (merge l r) s = effect r (effect l s) := by
  simp only [Valid] at h k
  apply S.ext <;> simp only [effect, merge] <;> close_goal

def blank : P := first 0

theorem blank_effect (s : S) : effect blank s = s := by
  apply S.ext <;> simp only [effect, blank, first] <;> close_goal

def summary (xs : List Int) : P := xs.foldl push blank

theorem valid_fold (xs : List Int) (p : P) (h : Valid p) : Valid (xs.foldl push p) := by
  induction xs generalizing p with
  | nil => exact h
  | cons x xs ih => exact ih _ (valid_push p x h)

theorem folds (xs : List Int) (p : P) (s : S) (h : Valid p) :
    effect (xs.foldl push p) s = xs.foldl step (effect p s) := by
  induction xs generalizing p with
  | nil => rfl
  | cons x xs ih => rw [List.foldl_cons, ih _ (valid_push p x h), push_step p s x h]; rfl

theorem mergeable (a b : List Int) :
    answer (effect (merge (summary a) (summary b)) start) = source (a ++ b) := by
  have ha := valid_fold a blank (valid_first 0)
  have hb := valid_fold b blank (valid_first 0)
  unfold source summary answer
  rw [← decode_start, ← decode_fold _ _ reached_start]
  rw [merge_step _ _ _ ha hb, folds a blank _ (valid_first 0), folds b blank _ (valid_first 0),
    blank_effect, blank_effect, List.foldl_append]

/-- Any number of chunks, merged in any grouping. -/
inductive Grouping where
  | chunk (xs : List Int)
  | join (l r : Grouping)

def Grouping.input : Grouping → List Int
  | .chunk xs => xs
  | .join l r => l.input ++ r.input

def Grouping.total : Grouping → P
  | .chunk xs => summary xs
  | .join l r => merge l.total r.total

theorem grouping_total (g : Grouping) :
    Valid g.total ∧ ∀ s, effect g.total s = g.input.foldl step s := by
  induction g with
  | chunk xs =>
    exact ⟨valid_fold xs blank (valid_first 0), fun s => by
      rw [Grouping.total, summary, folds xs blank s (valid_first 0), blank_effect]; rfl⟩
  | join l r ihl ihr =>
    obtain ⟨hl, el⟩ := ihl
    obtain ⟨hr, er⟩ := ihr
    refine ⟨valid_merge _ _ hl hr, fun s => ?_⟩
    rw [Grouping.total, merge_step _ _ _ hl hr, el, er, Grouping.input, List.foldl_append]

theorem any_grouping (g : Grouping) :
    answer (effect g.total start) = source g.input := by
  unfold source answer
  rw [(grouping_total g).2, decode_fold _ _ reached_start, decode_start]

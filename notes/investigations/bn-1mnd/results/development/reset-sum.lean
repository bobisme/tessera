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
  s_t : Int
  s_e : Int

/-- The state the search worked on. -/
@[ext] structure S where
  s_t : Int
  s_e : Int

@[ext] structure P where
  p0 : Int
  p1 : Int
  p2 : Int
  p3 : Int

/-- One update of the source program. -/
def sourceStep (s : Source) (x : Int) : Source :=
  { s_t := (((if (decide (((x : Int)) = 0)) = true then (((0) : Int)) else ((x + s.s_t : Int))) : Int))
    s_e := ((s.s_e + (x * s.s_t) : Int)) }

def sourceStart : Source :=
  { s_t := (((0) : Int))
    s_e := (((0) : Int)) }

def sourceAnswer (s : Source) : Int :=
  ((s.s_e : Int))

def source (xs : List Int) : Int := sourceAnswer (xs.foldl sourceStep sourceStart)

def step (s : S) (x : Int) : S :=
  { s_t := (((if (decide (((x : Int)) = 0)) = true then (((0) : Int)) else ((x + s.s_t : Int))) : Int))
    s_e := ((s.s_e + (x * s.s_t) : Int)) }

def start : S :=
  { s_t := (((0) : Int))
    s_e := (((0) : Int)) }

def decode (s : S) : Source :=
  { s_t := ((s.s_t : Int))
    s_e := ((s.s_e : Int)) }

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
  { s_t := ((s.s_t + p.p0 + (p.p1 * s.s_t) : Int))
    s_e := ((p.p2 + s.s_e + (s.s_t * p.p3) : Int)) }

def push (p : P) (x : Int) : P :=
  { p0 := ((p.p0 + (if (decide (((x : Int)) = 0)) = true then (((0) : Int)) else ((x : Int))) + (p.p0 * (if (decide (((x : Int)) = 0)) = true then (((-1) : Int)) else (((0) : Int)))) : Int))
    p1 := ((p.p1 + (if (decide (((x : Int)) = 0)) = true then (((-1) : Int)) else (((0) : Int))) + (p.p1 * (if (decide (((x : Int)) = 0)) = true then (((-1) : Int)) else (((0) : Int)))) : Int))
    p2 := ((p.p2 + (x * p.p0) : Int))
    p3 := ((x + p.p3 + (x * p.p1) : Int)) }

def merge (l r : P) : P :=
  { p0 := ((l.p0 + r.p0 + (r.p1 * l.p0) : Int))
    p1 := ((l.p1 + r.p1 + (l.p1 * r.p1) : Int))
    p2 := ((l.p2 + r.p2 + (r.p3 * l.p0) : Int))
    p3 := ((l.p3 + r.p3 + (l.p1 * r.p3) : Int)) }

/-- Facts about the kept flags that every operation preserves. -/
def Valid (p : P) : Prop :=
  True

def first (x : Int) : P :=
  { p0 := (((0) : Int))
    p1 := (((0) : Int))
    p2 := (((0) : Int))
    p3 := (((0) : Int)) }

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

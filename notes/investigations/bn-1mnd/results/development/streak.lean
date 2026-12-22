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
  s_run : Int
  s_best : Int

/-- The state the search worked on. -/
@[ext] structure S where
  s_run : Int
  s_best : Int

@[ext] structure P where
  p0 : Bool
  p1 : Int
  p3 : Int
  p5 : Int
  p6 : Bool
  p7 : Int

/-- One update of the source program. -/
def sourceStep (s : Source) (x : Int) : Source :=
  { s_run := (((if (decide (((x : Int)) ≤ 0)) = true then (((-1) : Int)) else ((s.s_run : Int))) + (1) : Int))
    s_best := (((if (decide (((s.s_best + (-1) * (if (decide (((x : Int)) ≤ 0)) = true then (((-1) : Int)) else ((s.s_run : Int))) : Int)) ≤ 0)) = true then (((if (decide (((x : Int)) ≤ 0)) = true then (((-1) : Int)) else ((s.s_run : Int))) + (1) : Int)) else ((s.s_best : Int))) : Int)) }

def sourceStart : Source :=
  { s_run := (((0) : Int))
    s_best := (((0) : Int)) }

def sourceAnswer (s : Source) : Int :=
  ((s.s_best : Int))

def source (xs : List Int) : Int := sourceAnswer (xs.foldl sourceStep sourceStart)

def step (s : S) (x : Int) : S :=
  { s_run := (((if (decide (((x : Int)) ≤ 0)) = true then (((-1) : Int)) else ((s.s_run : Int))) + (1) : Int))
    s_best := (((max ((s.s_best : Int)) (((if (decide (((x : Int)) ≤ 0)) = true then (((-1) : Int)) else ((s.s_run : Int))) + (1) : Int))) : Int)) }

def start : S :=
  { s_run := (((0) : Int))
    s_best := (((0) : Int)) }

def decode (s : S) : Source :=
  { s_run := ((s.s_run : Int))
    s_best := ((s.s_best : Int)) }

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
  { s_run := (((if p.p0 = true then ((p.p1 : Int)) else ((p.p3 + s.s_run : Int))) : Int))
    s_best := (((if p.p6 = true then (((max (((if p.p0 = true then (((max ((p.p5 : Int)) ((s.s_best : Int))) : Int)) else ((s.s_best : Int))) : Int)) ((p.p7 + s.s_run + (1) : Int))) : Int)) else (((if p.p0 = true then (((max ((p.p5 : Int)) ((s.s_best : Int))) : Int)) else ((s.s_best : Int))) : Int))) : Int)) }

def push (p : P) (x : Int) : P :=
  { p0 := (!((!(decide (((x : Int)) ≤ 0))) && (!(p.p0 && (!(decide (((x : Int)) ≤ 0)))))))
    p1 := (((if (decide (((x : Int)) ≤ 0)) = true then (((if (p.p0 && (!(decide (((x : Int)) ≤ 0)))) = true then (((max (((0) : Int)) ((p.p1 + (1) : Int))) : Int)) else (((0) : Int))) + (-1) : Int)) else ((p.p1 : Int))) + (1) : Int))
    p3 := ((p.p3 + (1) : Int))
    p5 := (((if ((!p.p0) && (!(decide (((x : Int)) ≤ 0)))) = true then ((p.p1 + (1) : Int)) else (((if (p.p0 && (!(decide (((x : Int)) ≤ 0)))) = true then (((max ((p.p1 + (1) : Int)) (((if (decide (((x : Int)) ≤ 0)) = true then (((if p.p0 = true then (((max (((0) : Int)) ((p.p5 : Int))) : Int)) else (((0) : Int))) : Int)) else ((p.p5 : Int))) : Int))) : Int)) else (((if (decide (((x : Int)) ≤ 0)) = true then (((if p.p0 = true then (((max (((0) : Int)) ((p.p5 : Int))) : Int)) else (((0) : Int))) : Int)) else ((p.p5 : Int))) : Int))) : Int))) : Int))
    p6 := (!((!p.p6) && (!((!p.p0) && (!(decide (((x : Int)) ≤ 0)))))))
    p7 := (((if p.p6 = true then (((if ((!p.p0) && (!(decide (((x : Int)) ≤ 0)))) = true then (((max ((p.p3 : Int)) ((p.p7 : Int))) : Int)) else ((p.p7 : Int))) : Int)) else ((p.p3 : Int))) : Int)) }

def merge (l r : P) : P :=
  { p0 := (!((!r.p0) && (!(l.p0 && (!r.p0)))))
    p1 := (((if r.p0 = true then ((r.p1 : Int)) else ((l.p1 + r.p3 : Int))) : Int))
    p3 := ((l.p3 + r.p3 : Int))
    p5 := (((if ((!l.p0) && (!r.p0)) = true then ((l.p1 + r.p7 + (1) : Int)) else (((if (l.p0 && r.p6) = true then (((max ((l.p1 + r.p7 + (1) : Int)) (((if r.p0 = true then (((if l.p0 = true then (((max ((l.p5 : Int)) ((r.p5 : Int))) : Int)) else ((r.p5 : Int))) : Int)) else ((l.p5 : Int))) : Int))) : Int)) else (((if r.p0 = true then (((if l.p0 = true then (((max ((l.p5 : Int)) ((r.p5 : Int))) : Int)) else ((r.p5 : Int))) : Int)) else ((l.p5 : Int))) : Int))) : Int))) : Int))
    p6 := (!((!l.p6) && (!((!l.p0) && r.p6))))
    p7 := (((if l.p6 = true then (((if ((!l.p0) && r.p6) = true then (((max ((l.p7 : Int)) ((l.p3 + r.p7 : Int))) : Int)) else ((l.p7 : Int))) : Int)) else ((l.p3 + r.p7 : Int))) : Int)) }

/-- Facts about the kept flags that every operation preserves. -/
def Valid (p : P) : Prop :=
  True

def first (x : Int) : P :=
  { p0 := false
    p1 := (((0) : Int))
    p3 := (((0) : Int))
    p5 := (((0) : Int))
    p6 := false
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

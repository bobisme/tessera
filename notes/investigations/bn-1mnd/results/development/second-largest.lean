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
  s_m : Int
  s_n : Int

/-- The state the search worked on. -/
@[ext] structure S where
  s_m : Int
  s_n : Int

@[ext] structure P where
  p0 : Int
  p1 : Bool
  p2 : Int
  p3 : Int
  p4 : Int

/-- One update of the source program. -/
def sourceStep (s : Source) (x : Int) : Source :=
  { s_m := (((if (decide (((x + (-1) * s.s_m : Int)) ≤ 0)) = true then ((s.s_m : Int)) else ((x : Int))) : Int))
    s_n := (((if (decide (((x + (-1) * s.s_m : Int)) ≤ 0)) = true then (((if (decide (((s.s_n + (-1) * x + (1) : Int)) ≤ 0)) = true then ((x : Int)) else ((s.s_n : Int))) : Int)) else ((s.s_m : Int))) : Int)) }

def sourceStart : Source :=
  { s_m := (((-1000) : Int))
    s_n := (((-1000) : Int)) }

def sourceAnswer (s : Source) : Int :=
  ((s.s_n : Int))

def source (xs : List Int) : Int := sourceAnswer (xs.foldl sourceStep sourceStart)

def step (s : S) (x : Int) : S :=
  { s_m := (((max ((x : Int)) ((s.s_m : Int))) : Int))
    s_n := (((min ((s.s_m : Int)) (((max ((s.s_n : Int)) ((x : Int))) : Int))) : Int)) }

def start : S :=
  { s_m := (((-1000) : Int))
    s_n := (((-1000) : Int)) }

def decode (s : S) : Source :=
  { s_m := ((s.s_m : Int))
    s_n := ((s.s_n : Int)) }

def answer (s : S) : Int := sourceAnswer (decode s)

/-- True of every state the program reaches. -/
def Reached (s : S) : Prop :=
  (decide (((s.s_n + (-1) * s.s_m : Int)) ≤ 0)) = true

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
  { s_m := (((max ((p.p0 : Int)) ((s.s_m : Int))) : Int))
    s_n := (((max (((if p.p1 = true then (((max (max ((p.p2 : Int)) (((min ((p.p3 : Int)) ((s.s_m : Int))) : Int))) (((min (min ((s.s_n : Int)) ((p.p4 : Int))) ((s.s_m : Int))) : Int))) : Int)) else (((min ((p.p3 : Int)) ((s.s_m : Int))) : Int))) : Int)) (((min ((s.s_n : Int)) ((s.s_m : Int))) : Int))) : Int)) }

def push (p : P) (x : Int) : P :=
  { p0 := (((max ((x : Int)) ((p.p0 : Int))) : Int))
    p1 := true
    p2 := (((if p.p1 = true then (((max (((min ((x : Int)) ((p.p0 : Int))) : Int)) (((min ((p.p2 : Int)) ((p.p0 : Int))) : Int))) : Int)) else (((min ((x : Int)) ((p.p0 : Int))) : Int))) : Int))
    p3 := (((max (max ((x : Int)) ((p.p3 : Int))) (((if p.p1 = true then (((max ((p.p2 : Int)) (((min ((p.p0 : Int)) ((p.p3 : Int))) : Int))) : Int)) else (((min ((p.p0 : Int)) ((p.p3 : Int))) : Int))) : Int))) : Int))
    p4 := (((if p.p1 = true then (((max (max ((p.p0 : Int)) ((p.p4 : Int))) (((min ((p.p0 : Int)) ((p.p4 : Int))) : Int))) : Int)) else ((p.p0 : Int))) : Int)) }

def merge (l r : P) : P :=
  { p0 := (((max ((l.p0 : Int)) ((r.p0 : Int))) : Int))
    p1 := true
    p2 := (((if l.p1 = true then (((max (((min ((l.p2 : Int)) ((l.p0 : Int))) : Int)) (((if r.p1 = true then (((max (max ((r.p2 : Int)) (((min ((r.p3 : Int)) ((l.p0 : Int))) : Int))) (((min (min ((l.p2 : Int)) ((l.p0 : Int))) ((r.p4 : Int))) : Int))) : Int)) else (((min ((r.p3 : Int)) ((l.p0 : Int))) : Int))) : Int))) : Int)) else (((if r.p1 = true then (((max ((r.p2 : Int)) (((min ((r.p3 : Int)) ((l.p0 : Int))) : Int))) : Int)) else (((min ((r.p3 : Int)) ((l.p0 : Int))) : Int))) : Int))) : Int))
    p3 := (((max (max ((l.p3 : Int)) (((if r.p1 = true then (((max (max ((r.p3 : Int)) (((if l.p1 = true then (((max (((min (min ((l.p3 : Int)) ((l.p0 : Int))) ((r.p4 : Int))) : Int)) (((min ((l.p2 : Int)) ((r.p4 : Int))) : Int))) : Int)) else (((min (min ((l.p3 : Int)) ((l.p0 : Int))) ((r.p4 : Int))) : Int))) : Int))) (((min ((l.p3 : Int)) ((r.p4 : Int))) : Int))) : Int)) else ((r.p3 : Int))) : Int))) (((if l.p1 = true then (((max ((l.p2 : Int)) (((min ((l.p3 : Int)) ((l.p0 : Int))) : Int))) : Int)) else (((min ((l.p3 : Int)) ((l.p0 : Int))) : Int))) : Int))) : Int))
    p4 := (((if r.p1 = true then (((max (max ((r.p4 : Int)) (((if l.p1 = true then (((max (max (((min ((l.p0 : Int)) ((r.p4 : Int))) : Int)) (((min (min ((l.p0 : Int)) ((l.p4 : Int))) ((r.p4 : Int))) : Int))) (((min ((l.p4 : Int)) ((r.p4 : Int))) : Int))) : Int)) else (((min ((l.p0 : Int)) ((r.p4 : Int))) : Int))) : Int))) (((if l.p1 = true then (((max (max ((l.p0 : Int)) ((l.p4 : Int))) (((min ((l.p0 : Int)) ((l.p4 : Int))) : Int))) : Int)) else ((l.p0 : Int))) : Int))) : Int)) else (((if l.p1 = true then (((max (max ((l.p0 : Int)) ((l.p4 : Int))) (((min ((l.p0 : Int)) ((l.p4 : Int))) : Int))) : Int)) else ((l.p0 : Int))) : Int))) : Int)) }

/-- Facts about the kept flags that every operation preserves. -/
def Valid (p : P) : Prop :=
  True

def first (x : Int) : P :=
  { p0 := ((x : Int))
    p1 := false
    p2 := (((0) : Int))
    p3 := ((x : Int))
    p4 := (((0) : Int)) }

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

theorem first_step (s : S) (x : Int) : effect (first x) s = step s x := by
  apply S.ext <;> simp only [effect, step, first] <;> close_goal

/-- `none` marks an empty chunk. -/
def pushed : Option P → Int → Option P
  | none, x => some (first x)
  | some p, x => some (push p x)

def applied : Option P → S → S
  | none, s => s
  | some p, s => effect p s

def merged : Option P → Option P → Option P
  | none, r => r
  | some l, none => some l
  | some l, some r => some (merge l r)

def Sound : Option P → Prop
  | none => True
  | some p => Valid p

def summary (xs : List Int) : Option P := xs.foldl pushed none

theorem sound_pushed (p : Option P) (x : Int) (h : Sound p) : Sound (pushed p x) := by
  cases p with
  | none => exact valid_first x
  | some p => exact valid_push p x h

theorem sound_fold (xs : List Int) (p : Option P) (h : Sound p) :
    Sound (xs.foldl pushed p) := by
  induction xs generalizing p with
  | nil => exact h
  | cons x xs ih => exact ih _ (sound_pushed p x h)

theorem pushed_step (p : Option P) (s : S) (x : Int) (h : Sound p) :
    applied (pushed p x) s = step (applied p s) x := by
  cases p with
  | none => exact first_step s x
  | some p => exact push_step p s x h

theorem folds (xs : List Int) (p : Option P) (s : S) (h : Sound p) :
    applied (xs.foldl pushed p) s = xs.foldl step (applied p s) := by
  induction xs generalizing p with
  | nil => rfl
  | cons x xs ih =>
    rw [List.foldl_cons, ih _ (sound_pushed p x h), pushed_step p s x h]; rfl

theorem merged_applied (l r : Option P) (s : S) (h : Sound l) (k : Sound r) :
    applied (merged l r) s = applied r (applied l s) := by
  cases l <;> cases r
  · rfl
  · rfl
  · rfl
  · exact merge_step _ _ s h k

theorem mergeable (a b : List Int) :
    answer (applied (merged (summary a) (summary b)) start) = source (a ++ b) := by
  have ha := sound_fold a none trivial
  have hb := sound_fold b none trivial
  unfold source summary answer
  rw [← decode_start, ← decode_fold _ _ reached_start]
  rw [merged_applied _ _ _ ha hb, folds a none _ trivial, folds b none _ trivial,
    List.foldl_append]
  rfl

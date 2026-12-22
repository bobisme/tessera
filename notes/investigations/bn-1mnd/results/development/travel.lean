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
  s_seen : Bool
  s_last : Int
  s_d : Int

/-- The state the search worked on. -/
@[ext] structure S where
  s_seen : Bool
  s_last : Int
  s_d : Int

@[ext] structure P where
  p0 : Int
  p1 : Int
  p2 : Int
  p3 : Int

/-- One update of the source program. -/
def sourceStep (s : Source) (x : Int) : Source :=
  { s_seen := true
    s_last := ((x : Int))
    s_d := (((if s.s_seen = true then ((s.s_d + (if (decide (((x + (-1) * s.s_last : Int)) ≤ 0)) = true then (((-1) * x + s.s_last : Int)) else ((x + (-1) * s.s_last : Int))) : Int)) else (((0) : Int))) : Int)) }

def sourceStart : Source :=
  { s_seen := false
    s_last := (((0) : Int))
    s_d := (((0) : Int)) }

def sourceAnswer (s : Source) : Int :=
  ((s.s_d : Int))

def source (xs : List Int) : Int := sourceAnswer (xs.foldl sourceStep sourceStart)

def step (s : S) (x : Int) : S :=
  { s_seen := true
    s_last := ((x : Int))
    s_d := (((if s.s_seen = true then ((s.s_d + (max ((x + (-1) * s.s_last : Int)) (((-1) * x + s.s_last : Int))) : Int)) else (((0) : Int))) : Int)) }

def start : S :=
  { s_seen := false
    s_last := (((0) : Int))
    s_d := (((0) : Int)) }

def decode (s : S) : Source :=
  { s_seen := s.s_seen
    s_last := ((s.s_last : Int))
    s_d := ((s.s_d : Int)) }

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
  { s_seen := true
    s_last := ((p.p0 : Int))
    s_d := (((if s.s_seen = true then (((max ((p.p1 + (-1) * s.s_last + s.s_d : Int)) ((p.p2 + s.s_last + s.s_d : Int))) : Int)) else ((p.p3 : Int))) : Int)) }

def push (p : P) (x : Int) : P :=
  { p0 := ((x : Int))
    p1 := (((max ((x + p.p1 + (-1) * p.p0 : Int)) (((-1) * x + p.p1 + p.p0 : Int))) : Int))
    p2 := (((max (((-1) * x + p.p2 + p.p0 : Int)) ((x + p.p2 + (-1) * p.p0 : Int))) : Int))
    p3 := (((max ((x + (-1) * p.p0 + p.p3 : Int)) (((-1) * x + p.p0 + p.p3 : Int))) : Int)) }

def merge (l r : P) : P :=
  { p0 := ((r.p0 : Int))
    p1 := (((max ((l.p1 + r.p1 + (-1) * l.p0 : Int)) ((l.p1 + r.p2 + l.p0 : Int))) : Int))
    p2 := (((max ((l.p2 + r.p1 + (-1) * l.p0 : Int)) ((l.p2 + r.p2 + l.p0 : Int))) : Int))
    p3 := (((max ((r.p1 + l.p3 + (-1) * l.p0 : Int)) ((r.p2 + l.p3 + l.p0 : Int))) : Int)) }

/-- Facts about the kept flags that every operation preserves. -/
def Valid (p : P) : Prop :=
  True

def first (x : Int) : P :=
  { p0 := ((x : Int))
    p1 := ((x : Int))
    p2 := (((-1) * x : Int))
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

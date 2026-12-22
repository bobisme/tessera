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
  s_k : Int
  s_t : Int

/-- The state the search worked on. -/
@[ext] structure S where
  s_k_is1 : Bool
  s_k_is0 : Bool
  s_t : Int

@[ext] structure P where
  p0 : Bool
  p1 : Bool
  p2 : Bool
  p3 : Bool
  p4 : Bool
  p5 : Bool
  p6 : Int
  p7 : Int
  p8 : Int

/-- One update of the source program. -/
def sourceStep (s : Source) (x : Int) : Source :=
  { s_k := (((if (decide (((s.s_k + (-2) : Int)) = 0)) = true then (((-1) : Int)) else ((s.s_k : Int))) + (1) : Int))
    s_t := ((s.s_t + (if (decide (((s.s_k + (-2) : Int)) = 0)) = true then ((x : Int)) else (((0) : Int))) : Int)) }

def sourceStart : Source :=
  { s_k := (((0) : Int))
    s_t := (((0) : Int)) }

def sourceAnswer (s : Source) : Int :=
  ((s.s_t : Int))

def source (xs : List Int) : Int := sourceAnswer (xs.foldl sourceStep sourceStart)

def step (s : S) (x : Int) : S :=
  { s_k_is1 := (decide ((((if (decide ((((if s.s_k_is0 = true then (((-2) : Int)) else (((if s.s_k_is1 = true then (((-1) : Int)) else (((0) : Int))) : Int))) : Int)) = 0)) = true then (((-3) : Int)) else (((if s.s_k_is0 = true then (((-2) : Int)) else (((if s.s_k_is1 = true then (((-1) : Int)) else (((0) : Int))) : Int))) : Int))) + (2) : Int)) = 0))
    s_k_is0 := (decide ((((if (decide ((((if s.s_k_is0 = true then (((-2) : Int)) else (((if s.s_k_is1 = true then (((-1) : Int)) else (((0) : Int))) : Int))) : Int)) = 0)) = true then (((-3) : Int)) else (((if s.s_k_is0 = true then (((-2) : Int)) else (((if s.s_k_is1 = true then (((-1) : Int)) else (((0) : Int))) : Int))) : Int))) + (3) : Int)) = 0))
    s_t := ((s.s_t + (if (decide ((((if s.s_k_is0 = true then (((-2) : Int)) else (((if s.s_k_is1 = true then (((-1) : Int)) else (((0) : Int))) : Int))) : Int)) = 0)) = true then ((x : Int)) else (((0) : Int))) : Int)) }

def start : S :=
  { s_k_is1 := false
    s_k_is0 := true
    s_t := (((0) : Int)) }

def decode (s : S) : Source :=
  { s_k := (((if s.s_k_is0 = true then (((-2) : Int)) else (((if s.s_k_is1 = true then (((-1) : Int)) else (((0) : Int))) : Int))) + (2) : Int))
    s_t := ((s.s_t : Int)) }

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
  { s_k_is1 := (if s.s_k_is0 = true then p.p0 else (if s.s_k_is1 = true then p.p1 else p.p2))
    s_k_is0 := (if s.s_k_is0 = true then p.p3 else (if s.s_k_is1 = true then p.p4 else p.p5))
    s_t := ((s.s_t + (if s.s_k_is0 = true then ((p.p6 : Int)) else (((if s.s_k_is1 = true then ((p.p7 : Int)) else ((p.p8 : Int))) : Int))) : Int)) }

def push (p : P) (x : Int) : P :=
  { p0 := p.p3
    p1 := p.p4
    p2 := p.p5
    p3 := ((!p.p0) && (!p.p3))
    p4 := ((!p.p1) && (!p.p4))
    p5 := ((!p.p2) && (!p.p5))
    p6 := ((p.p6 + (if p.p3 = true then (((0) : Int)) else (((if p.p0 = true then (((0) : Int)) else ((x : Int))) : Int))) : Int))
    p7 := ((p.p7 + (if p.p4 = true then (((0) : Int)) else (((if p.p1 = true then (((0) : Int)) else ((x : Int))) : Int))) : Int))
    p8 := ((p.p8 + (if p.p5 = true then (((0) : Int)) else (((if p.p2 = true then (((0) : Int)) else ((x : Int))) : Int))) : Int)) }

def merge (l r : P) : P :=
  { p0 := (if l.p3 = true then r.p0 else (if l.p0 = true then r.p1 else r.p2))
    p1 := (if l.p4 = true then r.p0 else (if l.p1 = true then r.p1 else r.p2))
    p2 := (if l.p5 = true then r.p0 else (if l.p2 = true then r.p1 else r.p2))
    p3 := (if l.p3 = true then r.p3 else (if l.p0 = true then r.p4 else r.p5))
    p4 := (if l.p4 = true then r.p3 else (if l.p1 = true then r.p4 else r.p5))
    p5 := (if l.p5 = true then r.p3 else (if l.p2 = true then r.p4 else r.p5))
    p6 := ((l.p6 + (if l.p3 = true then ((r.p6 : Int)) else (((if l.p0 = true then ((r.p7 : Int)) else ((r.p8 : Int))) : Int))) : Int))
    p7 := ((l.p7 + (if l.p4 = true then ((r.p6 : Int)) else (((if l.p1 = true then ((r.p7 : Int)) else ((r.p8 : Int))) : Int))) : Int))
    p8 := ((l.p8 + (if l.p5 = true then ((r.p6 : Int)) else (((if l.p2 = true then ((r.p7 : Int)) else ((r.p8 : Int))) : Int))) : Int)) }

/-- Facts about the kept flags that every operation preserves. -/
def Valid (p : P) : Prop :=
  (!(p.p0 && p.p3)) = true ∧ (!(p.p1 && p.p4)) = true ∧ (!(p.p2 && p.p5)) = true

def first (x : Int) : P :=
  { p0 := true
    p1 := false
    p2 := false
    p3 := false
    p4 := false
    p5 := true
    p6 := (((0) : Int))
    p7 := (((0) : Int))
    p8 := ((x : Int)) }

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

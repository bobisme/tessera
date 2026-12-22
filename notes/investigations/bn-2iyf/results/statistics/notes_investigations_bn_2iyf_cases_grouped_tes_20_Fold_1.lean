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
  f1_x_value : Int
  f2_t17 : Int
  f3_t30 : Int
  f4_start_s_in_0 : Bool
  f5_start_s_v_count_1 : Int
  f6_start_s_v_sum_2 : Int
  f7_start_s_v_squares_3 : Int
  f8_start_s_v_low_4 : Int
  f9_start_s_v_high_5 : Int
deriving Inhabited

/-- Starting values that are not literals. Nothing is known about them. -/
opaque seed : X

@[ext] structure Source where
  s_in_0 : Bool
  s_v_count_1 : Int
  s_v_sum_2 : Int
  s_v_squares_3 : Int
  s_v_low_4 : Int
  s_v_high_5 : Int

/-- The state the search worked on. -/
@[ext] structure S where
  s_in_0 : Bool
  s_v_count_1 : Int
  s_v_sum_2 : Int
  s_v_squares_3 : Int
  s_v_low_4 : Int
  s_v_high_5 : Int

@[ext] structure P where
  p0 : Int
  p1 : Int
  p2 : Int
  p3 : Int
  p4 : Int
  p5 : Int

/-- One update of the source program. -/
def sourceStep (s : Source) (x : X) : Source :=
  { s_in_0 := true
    s_v_count_1 := (((if s.s_in_0 = true then ((s.s_v_count_1 : Int)) else (((0) : Int))) + (1) : Int))
    s_v_sum_2 := ((x.f1_x_value + (if s.s_in_0 = true then ((s.s_v_sum_2 : Int)) else (((0) : Int))) : Int))
    s_v_squares_3 := (((if s.s_in_0 = true then ((s.s_v_squares_3 + x.f3_t30 : Int)) else ((x.f2_t17 : Int))) : Int))
    s_v_low_4 := (((if s.s_in_0 = true then (((if (decide (((s.s_v_low_4 + (-1) * x.f1_x_value : Int)) ≤ 0)) = true then ((s.s_v_low_4 : Int)) else ((x.f1_x_value : Int))) : Int)) else ((x.f1_x_value : Int))) : Int))
    s_v_high_5 := (((if s.s_in_0 = true then (((if (decide (((s.s_v_high_5 + (-1) * x.f1_x_value + (1) : Int)) ≤ 0)) = true then ((x.f1_x_value : Int)) else ((s.s_v_high_5 : Int))) : Int)) else ((x.f1_x_value : Int))) : Int)) }

def sourceStart : Source :=
  { s_in_0 := seed.f4_start_s_in_0
    s_v_count_1 := ((seed.f5_start_s_v_count_1 : Int))
    s_v_sum_2 := ((seed.f6_start_s_v_sum_2 : Int))
    s_v_squares_3 := ((seed.f7_start_s_v_squares_3 : Int))
    s_v_low_4 := ((seed.f8_start_s_v_low_4 : Int))
    s_v_high_5 := ((seed.f9_start_s_v_high_5 : Int)) }

def sourceAnswer (s : Source) : Source := s

def source (xs : List X) : Source := sourceAnswer (xs.foldl sourceStep sourceStart)

def step (s : S) (x : X) : S :=
  { s_in_0 := true
    s_v_count_1 := (((if s.s_in_0 = true then ((s.s_v_count_1 : Int)) else (((0) : Int))) + (1) : Int))
    s_v_sum_2 := ((x.f1_x_value + (if s.s_in_0 = true then ((s.s_v_sum_2 : Int)) else (((0) : Int))) : Int))
    s_v_squares_3 := (((if s.s_in_0 = true then ((s.s_v_squares_3 + x.f3_t30 : Int)) else ((x.f2_t17 : Int))) : Int))
    s_v_low_4 := (((if s.s_in_0 = true then (((min ((s.s_v_low_4 : Int)) ((x.f1_x_value : Int))) : Int)) else ((x.f1_x_value : Int))) : Int))
    s_v_high_5 := (((if s.s_in_0 = true then (((max ((s.s_v_high_5 : Int)) ((x.f1_x_value : Int))) : Int)) else ((x.f1_x_value : Int))) : Int)) }

def start : S :=
  { s_in_0 := seed.f4_start_s_in_0
    s_v_count_1 := ((seed.f5_start_s_v_count_1 : Int))
    s_v_sum_2 := ((seed.f6_start_s_v_sum_2 : Int))
    s_v_squares_3 := ((seed.f7_start_s_v_squares_3 : Int))
    s_v_low_4 := ((seed.f8_start_s_v_low_4 : Int))
    s_v_high_5 := ((seed.f9_start_s_v_high_5 : Int)) }

def decode (s : S) : Source :=
  { s_in_0 := s.s_in_0
    s_v_count_1 := ((s.s_v_count_1 : Int))
    s_v_sum_2 := ((s.s_v_sum_2 : Int))
    s_v_squares_3 := ((s.s_v_squares_3 : Int))
    s_v_low_4 := ((s.s_v_low_4 : Int))
    s_v_high_5 := ((s.s_v_high_5 : Int)) }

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
  { s_in_0 := true
    s_v_count_1 := (((if s.s_in_0 = true then ((s.s_v_count_1 : Int)) else (((0) : Int))) + p.p0 + (1) : Int))
    s_v_sum_2 := (((if s.s_in_0 = true then ((s.s_v_sum_2 : Int)) else (((0) : Int))) + p.p1 : Int))
    s_v_squares_3 := (((if s.s_in_0 = true then ((s.s_v_squares_3 + p.p2 : Int)) else ((p.p3 : Int))) : Int))
    s_v_low_4 := (((if s.s_in_0 = true then (((min ((s.s_v_low_4 : Int)) ((p.p4 : Int))) : Int)) else ((p.p4 : Int))) : Int))
    s_v_high_5 := (((if s.s_in_0 = true then (((max ((s.s_v_high_5 : Int)) ((p.p5 : Int))) : Int)) else ((p.p5 : Int))) : Int)) }

def push (p : P) (x : X) : P :=
  { p0 := ((p.p0 + (1) : Int))
    p1 := ((x.f1_x_value + p.p1 : Int))
    p2 := ((x.f3_t30 + p.p2 : Int))
    p3 := ((x.f3_t30 + p.p3 : Int))
    p4 := (((min ((x.f1_x_value : Int)) ((p.p4 : Int))) : Int))
    p5 := (((max ((x.f1_x_value : Int)) ((p.p5 : Int))) : Int)) }

def merge (l r : P) : P :=
  { p0 := ((l.p0 + r.p0 + (1) : Int))
    p1 := ((l.p1 + r.p1 : Int))
    p2 := ((l.p2 + r.p2 : Int))
    p3 := ((l.p3 + r.p2 : Int))
    p4 := (((min ((l.p4 : Int)) ((r.p4 : Int))) : Int))
    p5 := (((max ((l.p5 : Int)) ((r.p5 : Int))) : Int)) }

/-- Facts about the kept flags that every operation preserves. -/
def Valid (p : P) : Prop :=
  True

def first (x : X) : P :=
  { p0 := (((0) : Int))
    p1 := ((x.f1_x_value : Int))
    p2 := ((x.f3_t30 : Int))
    p3 := ((x.f2_t17 : Int))
    p4 := ((x.f1_x_value : Int))
    p5 := ((x.f1_x_value : Int)) }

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

theorem first_step (s : S) (x : X) : effect (first x) s = step s x := by
  apply S.ext <;> simp only [effect, step, first] <;> close_goal

/-- `none` marks an empty chunk. -/
def pushed : Option P → X → Option P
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

def summary (xs : List X) : Option P := xs.foldl pushed none

theorem sound_pushed (p : Option P) (x : X) (h : Sound p) : Sound (pushed p x) := by
  cases p with
  | none => exact valid_first x
  | some p => exact valid_push p x h

theorem sound_fold (xs : List X) (p : Option P) (h : Sound p) :
    Sound (xs.foldl pushed p) := by
  induction xs generalizing p with
  | nil => exact h
  | cons x xs ih => exact ih _ (sound_pushed p x h)

theorem pushed_step (p : Option P) (s : S) (x : X) (h : Sound p) :
    applied (pushed p x) s = step (applied p s) x := by
  cases p with
  | none => exact first_step s x
  | some p => exact push_step p s x h

theorem folds (xs : List X) (p : Option P) (s : S) (h : Sound p) :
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

theorem sound_merged (l r : Option P) (h : Sound l) (k : Sound r) : Sound (merged l r) :=
  match l, r, h, k with
  | none, _, _, k => k
  | some _, none, h, _ => h
  | some a, some b, h, k => valid_merge a b h k

theorem mergeable (a b : List X) :
    answer (applied (merged (summary a) (summary b)) start) = source (a ++ b) := by
  have ha := sound_fold a none trivial
  have hb := sound_fold b none trivial
  unfold source summary answer
  rw [← decode_start, ← decode_fold _ _ reached_start]
  rw [merged_applied _ _ _ ha hb, folds a none _ trivial, folds b none _ trivial,
    List.foldl_append]
  rfl

/-- Any number of chunks, merged in any grouping. -/
inductive Grouping where
  | chunk (xs : List X)
  | join (l r : Grouping)

def Grouping.input : Grouping → List X
  | .chunk xs => xs
  | .join l r => l.input ++ r.input

def Grouping.total : Grouping → Option P
  | .chunk xs => summary xs
  | .join l r => merged l.total r.total

theorem grouping_total (g : Grouping) :
    Sound g.total ∧ ∀ s, applied g.total s = g.input.foldl step s := by
  induction g with
  | chunk xs =>
    exact ⟨sound_fold xs none trivial, fun s => by
      rw [Grouping.total, summary, folds xs none s trivial]; rfl⟩
  | join l r ihl ihr =>
    obtain ⟨hl, el⟩ := ihl
    obtain ⟨hr, er⟩ := ihr
    refine ⟨sound_merged _ _ hl hr, fun s => ?_⟩
    rw [Grouping.total, merged_applied _ _ _ hl hr, el, er, Grouping.input, List.foldl_append]

theorem any_grouping (g : Grouping) :
    answer (applied g.total start) = source g.input := by
  unfold source answer
  rw [(grouping_total g).2, decode_fold _ _ reached_start, decode_start]

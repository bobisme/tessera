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
  s_views : Int
  s_carts : Int
  s_orders : Int

/-- The state the search worked on. -/
@[ext] structure S where
  s_views : Int
  s_carts : Int
  s_orders : Int

@[ext] structure P where
  p0 : Int
  p1 : Int
  p2 : Int
  p3 : Int
  p4 : Int
  p5 : Int

/-- One update of the source program. -/
def sourceStep (s : Source) (x : Int) : Source :=
  { s_views := ((s.s_views + (if (decide (((x + (-1) : Int)) = 0)) = true then (((1) : Int)) else (((0) : Int))) : Int))
    s_carts := ((s.s_carts + (if (decide (((x + (-2) : Int)) = 0)) = true then ((s.s_views : Int)) else (((0) : Int))) : Int))
    s_orders := ((s.s_orders + (if (decide (((x + (-3) : Int)) = 0)) = true then ((s.s_carts : Int)) else (((0) : Int))) : Int)) }

def sourceStart : Source :=
  { s_views := (((0) : Int))
    s_carts := (((0) : Int))
    s_orders := (((0) : Int)) }

def sourceAnswer (s : Source) : Int :=
  ((s.s_orders : Int))

def source (xs : List Int) : Int := sourceAnswer (xs.foldl sourceStep sourceStart)

def step (s : S) (x : Int) : S :=
  { s_views := ((s.s_views + (if (decide (((x + (-1) : Int)) = 0)) = true then (((1) : Int)) else (((0) : Int))) : Int))
    s_carts := ((s.s_carts + (if (decide (((x + (-2) : Int)) = 0)) = true then ((s.s_views : Int)) else (((0) : Int))) : Int))
    s_orders := ((s.s_orders + (if (decide (((x + (-3) : Int)) = 0)) = true then ((s.s_carts : Int)) else (((0) : Int))) : Int)) }

def start : S :=
  { s_views := (((0) : Int))
    s_carts := (((0) : Int))
    s_orders := (((0) : Int)) }

def decode (s : S) : Source :=
  { s_views := ((s.s_views : Int))
    s_carts := ((s.s_carts : Int))
    s_orders := ((s.s_orders : Int)) }

def answer (s : S) : Int := sourceAnswer (decode s)

/-- True of every state the program reaches. -/
def Reached (s : S) : Prop :=
  (!(decide (((s.s_views + (1) : Int)) ≤ 0))) = true ∧ (!(decide (((s.s_carts + (1) : Int)) ≤ 0))) = true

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
  { s_views := ((p.p0 + s.s_views : Int))
    s_carts := ((p.p1 + s.s_carts + (p.p2 * s.s_views) : Int))
    s_orders := ((p.p3 + s.s_orders + (p.p4 * s.s_carts) + (p.p5 * s.s_views) : Int)) }

def push (p : P) (x : Int) : P :=
  { p0 := ((p.p0 + (if (decide (((x + (-1) : Int)) = 0)) = true then (((1) : Int)) else (((0) : Int))) : Int))
    p1 := ((p.p1 + (p.p0 * (if (decide (((x + (-2) : Int)) = 0)) = true then (((1) : Int)) else (((0) : Int)))) : Int))
    p2 := ((p.p2 + (if (decide (((x + (-2) : Int)) = 0)) = true then (((1) : Int)) else (((0) : Int))) : Int))
    p3 := ((p.p3 + (p.p1 * (if (decide (((x + (-3) : Int)) = 0)) = true then (((1) : Int)) else (((0) : Int)))) : Int))
    p4 := ((p.p4 + (if (decide (((x + (-3) : Int)) = 0)) = true then (((1) : Int)) else (((0) : Int))) : Int))
    p5 := ((p.p5 + (p.p2 * (if (decide (((x + (-3) : Int)) = 0)) = true then (((1) : Int)) else (((0) : Int)))) : Int)) }

def merge (l r : P) : P :=
  { p0 := ((l.p0 + r.p0 : Int))
    p1 := ((l.p1 + r.p1 + (l.p0 * r.p2) : Int))
    p2 := ((l.p2 + r.p2 : Int))
    p3 := ((l.p3 + r.p3 + (r.p4 * l.p1) + (l.p0 * r.p5) : Int))
    p4 := ((l.p4 + r.p4 : Int))
    p5 := ((l.p5 + r.p5 + (l.p2 * r.p4) : Int)) }

/-- Facts about the kept flags that every operation preserves. -/
def Valid (p : P) : Prop :=
  True

def first (x : Int) : P :=
  { p0 := (((0) : Int))
    p1 := (((0) : Int))
    p2 := (((0) : Int))
    p3 := (((0) : Int))
    p4 := (((0) : Int))
    p5 := (((0) : Int)) }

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

"""Write a Lean proof that merging two chunk summaries gives the original answer."""

from search import Node

HEADER = """-- Generated. The source fold, the discovered summary, and a proof that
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
"""


def ident(name):
    return name.replace(".", "_")


def text(e, field):
    go = lambda a: text(a, field)
    k, a = e.kind, e.args
    if k == "lin":
        parts = [go(t) if c == 1 else f"({c}) * {go(t)}" for t, c in a[1]]
        if a[0] or not parts:
            parts.append(f"({a[0]})")
        return "((" + " + ".join(parts) + " : Int))"
    if k in ("var", "bvar"):
        return field(a[0])
    if k in ("true", "false"):
        return k
    if k == "mul":
        return "(" + " * ".join(map(go, a)) + ")"
    if k in ("max", "min"):
        out = go(a[0])
        for t in a[1:]:
            out = f"({k} {out} {go(t)})"
        return out
    if k in ("ite", "bite"):
        return f"(if {go(a[0])} = true then {go(a[1])} else {go(a[2])})"
    if k == "fdiv":
        return f"({go(a[0])} / {a[1]})"
    if k == "quot":
        return f"(Int.tdiv {go(a[0])} {go(a[1])})"
    if k == "le0":
        return f"(decide ({go(a[0])} ≤ 0))"
    if k == "eq0":
        return f"(decide ({go(a[0])} = 0))"
    if k == "not":
        return f"(!{go(a[0])})"
    if k == "and":
        return "(" + " && ".join(map(go, a)) + ")"
    raise ValueError(k)


def record(values, field, indent="  "):
    rows = [f"{ident(n)} := {text(e, field)}" for n, e in values.items()]
    return "{ " + f"\n{indent}  ".join(rows) + " }" if rows else "{}"


def module(name, fold, m, found, effect):
    element = lambda n: n if n == "x" else f"x.{ident(n[2:])}"
    state_field = lambda n: element(n) if n == "x" or n.startswith("x.") else f"s.{ident(n)}"

    def kept(n):
        if n == "x" or n.startswith("x."):
            return element(n)
        if n.startswith("l."):
            return f"l.{ident(n[2:])}"
        if n.startswith("r."):
            return f"r.{ident(n[2:])}"
        return f"p.{ident(n)}"

    mixed = lambda n: state_field(n) if n in m.state else kept(n)
    lines = [HEADER, "@[ext] structure Source where"]
    lines += [f"  {ident(n)} : {k}" for n, k in fold.state.items()]
    lines += ["", "/-- The state the search worked on. -/", "@[ext] structure S where"]
    lines += [f"  {ident(n)} : {k}" for n, k in m.state.items()]
    lines += ["", "@[ext] structure P where"]
    lines += [f"  {ident(n)} : {'Bool' if k == 'bool' else 'Int'}" for n, k in found.kinds.items()]
    lines += [
        "",
        "/-- One update of the source program. -/",
        f"def sourceStep (s : Source) (x : Int) : Source :=\n  {record(fold.step, state_field)}",
        "",
        f"def sourceStart : Source :=\n  {record(fold.start, state_field)}",
        "",
        f"def sourceAnswer (s : Source) : Int :=\n  {text(fold.answer, state_field)}",
        "",
        "def source (xs : List Int) : Int := sourceAnswer (xs.foldl sourceStep sourceStart)",
        "",
        f"def step (s : S) (x : Int) : S :=\n  {record(m.step, state_field)}",
        "",
        f"def start : S :=\n  {record(m.start, state_field)}",
        "",
        f"def decode (s : S) : Source :=\n  {record(m.decode, state_field)}",
        "",
        "def answer (s : S) : Int := sourceAnswer (decode s)",
        "",
        "/-- True of every state the program reaches. -/",
        "def Reached (s : S) : Prop :=\n  "
        + (" ∧ ".join(f"{text(f, state_field)} = true" for f in m.facts) or "True"),
        "",
        BRIDGE,
        "/-- The state leaving a chunk, from the state entering it. -/",
        f"def effect (p : P) (s : S) : S :=\n  {record(effect, mixed)}",
        "",
        f"def push (p : P) (x : Int) : P :=\n  {record(found.push, kept)}",
        "",
        f"def merge (l r : P) : P :=\n  {record(found.merge, kept)}",
        "",
    ]
    valid = " ∧ ".join(f"{text(f, kept)} = true" for f in found.facts) or "True"
    lines += [
        "/-- Facts about the kept flags that every operation preserves. -/",
        f"def Valid (p : P) : Prop :=\n  {valid}",
        "",
        f"def first (x : Int) : P :=\n  {record(found.first, kept)}",
        "",
        PROOF,
        BLANK if found.empty else MARKED,
        GROUPS.replace("SUMMARY", "P" if found.empty else "Option P")
        .replace("MERGE", "merge" if found.empty else "merged")
        .replace("APPLY", "effect" if found.empty else "applied")
        .replace("SOUND", "Valid" if found.empty else "Sound")
        .replace("LEAF", GROUP_BLANK if found.empty else GROUP_MARKED)
        .replace("JOIN", "merge_step" if found.empty else "merged_applied")
        .replace("KEEP", "valid_merge _ _ hl hr" if found.empty else "sound_merged _ _ hl hr"),
    ]
    return "\n".join(lines)


BRIDGE = """theorem reached_start : Reached start := by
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
"""

PROOF = """theorem valid_first (x : Int) : Valid (first x) := by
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
"""

# The empty chunk is an ordinary summary: `first` does not depend on x.
BLANK = """def blank : P := first 0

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
"""

MARKED = """theorem first_step (s : S) (x : Int) : effect (first x) s = step s x := by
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

theorem sound_merged (l r : Option P) (h : Sound l) (k : Sound r) : Sound (merged l r) :=
  match l, r, h, k with
  | none, _, _, k => k
  | some _, none, h, _ => h
  | some a, some b, h, k => valid_merge a b h k

theorem mergeable (a b : List Int) :
    answer (applied (merged (summary a) (summary b)) start) = source (a ++ b) := by
  have ha := sound_fold a none trivial
  have hb := sound_fold b none trivial
  unfold source summary answer
  rw [← decode_start, ← decode_fold _ _ reached_start]
  rw [merged_applied _ _ _ ha hb, folds a none _ trivial, folds b none _ trivial,
    List.foldl_append]
  rfl
"""

GROUP_BLANK = """exact ⟨valid_fold xs blank (valid_first 0), fun s => by
      rw [Grouping.total, summary, folds xs blank s (valid_first 0), blank_effect]; rfl⟩"""
GROUP_MARKED = """exact ⟨sound_fold xs none trivial, fun s => by
      rw [Grouping.total, summary, folds xs none s trivial]; rfl⟩"""

GROUPS = """/-- Any number of chunks, merged in any grouping. -/
inductive Grouping where
  | chunk (xs : List Int)
  | join (l r : Grouping)

def Grouping.input : Grouping → List Int
  | .chunk xs => xs
  | .join l r => l.input ++ r.input

def Grouping.total : Grouping → SUMMARY
  | .chunk xs => summary xs
  | .join l r => MERGE l.total r.total

theorem grouping_total (g : Grouping) :
    SOUND g.total ∧ ∀ s, APPLY g.total s = g.input.foldl step s := by
  induction g with
  | chunk xs =>
    LEAF
  | join l r ihl ihr =>
    obtain ⟨hl, el⟩ := ihl
    obtain ⟨hr, er⟩ := ihr
    refine ⟨KEEP, fun s => ?_⟩
    rw [Grouping.total, JOIN _ _ _ hl hr, el, er, Grouping.input, List.foldl_append]

theorem any_grouping (g : Grouping) :
    answer (APPLY g.total start) = source g.input := by
  unfold source answer
  rw [(grouping_total g).2, decode_fold _ _ reached_start, decode_start]
"""

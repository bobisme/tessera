"""Turn one reduction in a typed graph into a fold the bn-1mnd search can read.

Anything that does not depend on the running state becomes an unknown fact
about the element, so a proof covers every value it could have.

Early exits: a failed tryFold keeps the state from before the failing element
and a token for that element, from which the error can be recomputed.

Tables: when a step only touches the entry for one key taken from its element,
the fold is read as one fold per key.
"""

import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent.parent / "bn-1mnd"))
from search import (  # noqa: E402
    FALSE, TRUE, Decline, Node, add, band, bnot, bor, bvar, constant, eq, ite, ivar, le, mul,
    num, quot, replace, scale, sub, variables,
)


class Unread(Decline):
    pass


class Op:
    """An unknown fact, or a part of one, named by its path."""

    def __init__(self, path, kind):
        self.path, self.kind = path, kind


class Var:
    """A value with cases: name -> (condition, payload)."""

    def __init__(self, cases):
        self.cases = cases


class Table:
    """The entry of a table at the element's key."""

    def __init__(self, present, value):
        self.present, self.value = present, value


def split_top(text, sep):
    parts, depth, at = [], 0, 0
    for i, c in enumerate(text):
        depth += (c in "([⟨") - (c in ")]⟩")
        if depth == 0 and text.startswith(sep, i):
            parts.append(text[at:i])
            at = i + len(sep)
    return parts + [text[at:]]


def parse(kind):
    """('Int',) ('Bool',) ('record', {name: kind}) ('cases', ...) ('map', k, v) ('token',)"""
    kind = kind.strip()
    if kind in ("Int", "Bool"):
        return (kind,)
    if kind == "Unit":
        return ("record", {})
    if kind.startswith("⟨") and kind.endswith("⟩"):
        return ("record", dict(p.split(": ", 1) for p in split_top(kind[1:-1], " ∥ ")))
    words = split_top(kind, " ")
    if len(words) == 1 and kind.startswith("(") and kind.endswith(")"):
        items = split_top(kind[1:-1], ", ")
        return parse(items[0]) if len(items) == 1 else ("record", {str(i): k for i, k in enumerate(items)})
    if words[0] == "Option" and len(words) == 2:
        return ("cases", {"None": [], "Some": [words[1]]})
    if words[0] == "Result" and len(words) == 3:
        return ("cases", {"Ok": [words[1]], "Err": []})  # Error values are not followed.
    if words[0] == "Map" and len(words) == 3:
        return ("map", words[1], words[2])
    if words[0] in ("Seq", "Vec", "Set"):
        return ("seq",)
    if kind in ("Real", "F32"):
        return ("real",)
    return ("token",)


NO_SOURCE = {"int", "bool", "product", "construct", "collection", "input"}


class Reader:
    def __init__(self, graph, at, concrete):
        self.g, self.steps, self.kinds = graph, graph["steps"], graph["kinds"]
        self.at, self.concrete = at, concrete
        self.loop = self.steps[at]
        self.slots, self.names, self.frames, self.key = {}, {}, [], None
        self.enums = {}
        for i, s in enumerate(self.steps):
            if s["op"] == "construct":
                self.enums.setdefault(self.kinds[i + 1], {})[s["case"]] = [self.kinds[j] for j in s["items"]]
        self.starts = {}
        for s in self.steps:
            for a, b, _ in s["blocks"]:
                if a < b:
                    self.starts.setdefault(a, set()).add(b)

    # Names -----------------------------------------------------------------

    def leaf(self, path, kind):
        name = self.names.get(path)
        if name is None:
            clean = re.sub(r"[^A-Za-z0-9]+", "_", path.split("/")[-1])[-24:].strip("_")
            name = self.names[path] = f"x.f{len(self.names)}_{clean}"
        return bvar(name) if kind == "Bool" else ivar(name)

    def parse(self, kind):
        out = parse(kind)
        return ("cases", self.enums[kind]) if out == ("token",) and kind in self.enums and "@" in kind else out

    def expand(self, v, kind):
        """The full structure of a value of this kind."""
        k = self.parse(kind)
        if isinstance(v, Table):
            return v
        if k[0] == "record":
            part = (lambda n, t: Op(f"{v.path}.{n}", t)) if isinstance(v, Op) else (lambda n, t: v[n])
            return {n: self.expand(part(n, t), t) for n, t in k[1].items()}
        if k[0] == "cases":
            if kind in self.enums and isinstance(v, Op):
                raise Unread("a variant whose cases are not all listed")
            out = {}
            for case, items in k[1].items():
                if isinstance(v, Op):
                    flag = self.leaf(f"{v.path}#{case}", "Bool")
                    out[case] = (flag, [self.expand(Op(f"{v.path}#{case}.{i}", t), t) for i, t in enumerate(items)])
                elif case in v.cases and v.cases[case][0] is not FALSE:
                    flag, payload = v.cases[case]
                    out[case] = (flag, [self.expand(p, t) for p, t in zip(payload, items)])
                else:
                    out[case] = (FALSE, [self.blank(t) for t in items])
            return Var(out)
        if isinstance(v, Op):
            return self.leaf(v.path, k[0])
        if not isinstance(v, Node):
            raise Unread(f"a value of type {kind.split('@')[0][:40]}")
        return v

    def blank(self, kind):
        k = self.parse(kind)
        if k[0] == "record":
            return {n: self.blank(t) for n, t in k[1].items()}
        if k[0] == "cases":
            return Var({c: (FALSE, [self.blank(t) for t in items]) for c, items in k[1].items()})
        return FALSE if k[0] == "Bool" else num(0)

    def join(self, c, a, b, kind):
        if c is TRUE or a is b:
            return a
        if c is FALSE:
            return b
        return self.mix(c, self.expand(a, kind), self.expand(b, kind))

    def mix(self, c, a, b):
        if isinstance(a, dict):
            return {n: self.mix(c, a[n], b[n]) for n in a}
        if isinstance(a, Var):
            # A case one side cannot have takes its payload from the other side.
            for v, w in ((a, b), (b, a)):
                for n, (f, _) in v.cases.items():
                    if f is FALSE:
                        v.cases[n] = (FALSE, w.cases[n][1])
            return Var({
                n: (self.mix(c, f, b.cases[n][0]), [self.mix(c, p, q) for p, q in zip(ps, b.cases[n][1])])
                for n, (f, ps) in a.cases.items()
            })
        if isinstance(a, Table):
            return Table(self.mix(c, a.present, b.present), self.mix(c, a.value, b.value))
        return ite(c, a, b)

    def equal(self, a, b):
        if isinstance(a, dict):
            out = TRUE
            for n in a:
                out = band(out, self.equal(a[n], b[n]))
            return out
        if isinstance(a, Var):
            out = FALSE
            for n, (f, ps) in a.cases.items():
                g, qs = b.cases[n]
                both = band(f, g)
                for p, q in zip(ps, qs):
                    both = band(both, self.equal(p, q))
                out = bor(out, both)
            return out
        if isinstance(a, Table):
            raise Unread("compares tables")
        if a.kind == "lin" and b.kind == "lin":
            return eq(a, b)
        return bor(band(a, b), band(bnot(a), bnot(b)))

    # Dependence on the running state ---------------------------------------

    def depends(self):
        steps, (start, end, _) = self.steps, self.loop["body"]
        out = [False] * (len(steps) + 1)
        out[self.state] = True
        feeds = {}
        for s in steps:
            if s["op"] == "repeat":
                feeds[s["state"]] = [s["src"], s["seed"], s["body"][2]]
                feeds[s["item"]] = [s["src"]]
            elif s["op"] == "map":
                feeds[s["item"]] = [s["src"]]
            elif s["op"] == "tryFold":
                a, b = s["arguments"]
                feeds[a], feeds[b] = [s["src"], s["seed"], s["body"][2]], [s["src"]]
        changed = True
        while changed:
            changed = False
            for i in range(start, end):
                if out[i + 1]:
                    continue
                s = steps[i]
                reads = s["refs"] + feeds.get(i + 1, [])
                if s["op"] not in NO_SOURCE:
                    reads = reads + [s["src"]]
                # An early exit inside a boundary can decide its result.
                inside = s["op"] == "boundary" and any(out[s["body"][0] + 1 : s["body"][1] + 1])
                if inside or any(out[r] for r in reads if r is not None):
                    out[i + 1] = changed = True
        exits = [False] * (len(steps) + 1)
        for i in range(start, end):
            s = steps[i]
            exits[i + 1] = s.get("name") == "?" or s["op"] not in ("boundary", "repeat", "tryFold", "map") and any(
                exits[j + 1] for a, b, _ in s["blocks"] for j in range(a, b)
            )
        return out, exits

    # Values ----------------------------------------------------------------

    def get(self, i):
        if i not in self.slots:
            self.slots[i] = self.fact(i)
        return self.slots[i]

    def fact(self, i):
        """A value that does not depend on the state."""
        if self.dep[i]:
            raise Unread("internal: state read too early")
        if i == 0:
            return Op("in", self.kinds[0])
        s, kind = self.steps[i - 1], self.kinds[i]
        op = s["op"]
        if op in ("int", "bool", "copy", "product", "construct", "sum", "field", "payload") or s.get("name") == "?":
            return self.compute(i, TRUE)
        if self.concrete and kind in ("Int", "Bool") and op in ("binary", "unary", "logical", "select"):
            try:
                return self.compute(i, TRUE)
            except Decline:
                pass
        return Op(f"t{i}", kind)

    def node(self, i):
        v = self.expand(self.get(i), self.kinds[i])
        if not isinstance(v, Node):
            raise Unread(f"arithmetic on {self.kinds[i].split('@')[0][:40]}")
        return v

    def full(self, i, kind=None):
        return self.expand(self.get(i), kind or self.kinds[i])

    def pick(self, v, case, index):
        """A payload. Its case has already been checked, so its flag is not needed."""
        if case == "Err":
            raise Unread("reads an error value")
        if isinstance(v, Op):
            k = self.parse(v.kind)
            if k[0] == "cases" and case in k[1] and v.kind not in self.enums:
                return Op(f"{v.path}#{case}.{index}", k[1][case][index])
            return Op(f"{v.path}#{case}.{index}", None)
        if not isinstance(v, Var) or case not in v.cases:
            return None
        return v.cases[case][1][index]

    def compute(self, i, cond):
        s, kind = self.steps[i - 1], self.kinds[i]
        op, name = s["op"], s.get("name")
        if op == "int":
            return num(s["value"])
        if op == "bool":
            return TRUE if s["value"] else FALSE
        if op == "copy":
            return self.get(s["src"])
        if op == "product":
            return self.layout(s["layout"])
        if op == "construct":
            return Var({s["case"]: (TRUE, [self.get(j) for j in s["items"]])})
        if op == "sum":
            return Var({s["case"]: (TRUE, [] if s["case"] == "None" else [self.get(s["src"])])})
        if op == "field":
            v = self.get(s["src"])
            return Op(f"{v.path}.{name}", kind) if isinstance(v, Op) else v[name]
        if op == "payload":
            v = self.pick(self.get(s["src"]), s["case"], s["index"])
            if v is None:
                return self.blank(kind)
            if isinstance(v, Op):
                v.kind = kind
            return v
        if name == "?":
            src = self.kinds[s["src"]]
            v = self.full(s["src"])
            good, bad = ("Some", "None") if src.startswith("Option") else ("Ok", "Err")
            if self.frames:
                self.frames[-1].append((band(cond, v.cases[bad][0]), Var({bad: (TRUE, [])})))
            return v.cases[good][1][0]
        if op == "update":
            return {**self.full(s["src"]), **{n: self.get(j) for n, j in s["fields"]}}
        if op == "getOr":
            v = self.full(s["src"])
            good = "Some" if "Some" in v.cases else "Ok"
            return self.join(v.cases[good][0], v.cases[good][1][0], self.get(s["default"]), kind)
        if op == "unary":
            v = self.node(s["src"])
            if name == "Neg" and v.kind == "lin":
                return scale(v, -1)
            if name == "Not":
                return bnot(v)
            if name == "ToInt":
                return v
        if op == "binary":
            return self.binary(name, s["src"], s["rhs"])
        if op == "logical":
            a = self.node(s["src"])
            b = self.block(s["rhs"], band(cond, a if s["and"] else bnot(a)), "Bool")
            return band(a, b) if s["and"] else bor(a, b)
        if op == "select":
            c = self.node(s["src"])
            a = self.block(s["arms"][0], band(cond, c), kind)
            b = self.block(s["arms"][1], band(cond, bnot(c)), kind)
            return self.join(c, a, b, kind)
        if op == "match":
            return self.match(s, cond, kind)
        if op == "boundary":
            self.frames.append([])
            out = self.block(s["body"], cond, kind)
            for c, exit in reversed(self.frames.pop()):
                out = self.join(c, exit, out, kind)
            return out
        if name == "comparison chain":
            out = self.node(s["src"])
            for link in s["blocks"]:
                out = band(out, self.expand(self.block(link, band(cond, out), "Bool"), "Bool"))
            return out
        if name in ("ensures", "requires"):
            return Op("unit", "Unit")
        if op == "call" and name in ("containsKey", "mapGet", "mapInsert", "mapRemove"):
            return self.table(s)
        raise Unread(f"uses {name or s.get('kind') or op}")

    def layout(self, l):
        if isinstance(l, int):
            return self.get(l)
        items = l["record"] if "record" in l else [(str(i), v) for i, v in enumerate(l["tuple"])]
        return {n: self.layout(v) for n, v in items}

    def table(self, s):
        table, at = self.get(s["src"]), s["args"][0]
        if not isinstance(table, Table):
            raise Unread("reads another table by a key from the state")
        if self.dep[at]:
            raise Unread("a table key depends on the state")
        key = repr(self.expand(self.get(at), self.kinds[at]))
        if self.key not in (None, key):
            raise Unread("touches several keys")
        self.key = key
        value = parse(self.kinds[s["src"]])[2]
        return {
            "containsKey": lambda: table.present,
            "mapGet": lambda: table.value,
            "mapInsert": lambda: Table(TRUE, self.full(s["args"][1], value)),
            "mapRemove": lambda: Table(FALSE, self.blank(value)),
        }[s["name"]]()

    def binary(self, name, i, j):
        if name in ("Equal", "Unequal"):
            kind = max(self.kinds[i], self.kinds[j], key=lambda k: "Never" not in k)
            if "Result" in kind:
                raise Unread("compares errors")
            same = self.equal(self.full(i, kind), self.full(j, kind))
            return same if name == "Equal" else bnot(same)
        for k in (self.kinds[i], self.kinds[j]):
            if k != "Int":
                raise Unread(f"{name} on {k.split('@')[0][:30]}")
        a, b = self.node(i), self.node(j)
        ops = {
            "Add": lambda: add(a, b), "Sub": lambda: sub(a, b), "Mul": lambda: mul(a, b),
            "Quotient": lambda: quot(a, b), "Less": lambda: bnot(le(b, a)), "LessEqual": lambda: le(a, b),
            "Greater": lambda: bnot(le(a, b)), "GreaterEqual": lambda: le(b, a),
        }
        if name not in ops:
            raise Unread(f"uses {name}")
        return ops[name]()

    def matches(self, p, v, kind):
        if "any" in p:
            return TRUE
        if "case" in p and isinstance(v, Op) and self.parse(v.kind or kind)[0] in ("token", "cases") and "@" in kind:
            if not all("any" in q for q in p["items"]):
                raise Unread("a nested pattern on an unlisted variant")
            return self.leaf(f"{v.path}#{p['case']}", "Bool")
        k = self.parse(kind)
        if "case" not in p and k[0] == "record":
            items = p.get("record") or [(str(i), q) for i, q in enumerate(p.get("tuple", []))]
            out = TRUE
            for n, q in items:
                part = Op(f"{v.path}.{n}", k[1][n]) if isinstance(v, Op) else v[n]
                out = band(out, self.matches(q, part, k[1][n]))
            return out
        v = self.expand(v, kind)
        if "case" in p and isinstance(v, Var) and p["case"] not in v.cases and kind in self.enums:
            return FALSE  # No step of this program builds that case.
        if "bool" in p:
            return v if p["bool"] else bnot(v)
        if "int" in p:
            lo, hi = p["int"]
            return eq(v, num(lo)) if lo == hi else band(le(num(lo), v), le(v, num(hi)))
        if "case" in p:
            if not isinstance(v, Var) or p["case"] not in v.cases:
                raise Unread(f"matches {p['case']}")
            out, payload = v.cases[p["case"]]
            if p["case"] == "Err":
                if not all("any" in q for q in p["items"]):
                    raise Unread("matches inside an error value")
                return out
            for q, w, t in zip(p["items"], payload, k[1][p["case"]]):
                out = band(out, self.matches(q, w, t))
            return out
        raise Unread("pattern")

    def match(self, s, cond, kind):
        arms, left = [], cond
        for arm in s["arms"]:
            c = self.matches(arm["pattern"], self.get(s["src"]), self.kinds[s["src"]])
            guard = self.block(arm["guard"], band(left, c), "Bool") if arm["guarded"] else None
            if guard is None:
                self.run(arm["guard"], band(left, c))
            else:
                c = band(c, self.expand(guard, "Bool"))
            arms.append((c, self.block(arm["body"], band(left, c), kind)))
            left = band(left, bnot(c))
            if c is TRUE:
                break
        out = arms[-1][1]
        for c, v in reversed(arms[:-1]):
            out = self.join(c, v, out, kind)
        return out

    def run(self, block, cond):
        start, end, _ = block
        i = start
        while i < end:
            inner = [b for b in self.starts.get(i, ()) if b < end]
            if inner:
                i = max(inner)
                continue
            if self.dep[i + 1] and i + 1 not in self.slots:
                depth = len(self.frames)
                try:
                    self.slots[i + 1] = self.compute(i + 1, cond)
                except Unread as e:
                    if self.exits[i + 1]:
                        raise
                    del self.frames[depth:]
                    # Matters only if the next state uses this value.
                    self.slots[i + 1] = Op(f"unread:{e}", self.kinds[i + 1])
            elif self.exits[i + 1]:
                self.compute(i + 1, cond)
            i += 1

    def block(self, block, cond, kind):
        self.run(block, cond)
        v = self.get(block[2])
        return v if isinstance(v, Op) and kind not in ("Int", "Bool") else self.expand(v, kind)

    # The fold --------------------------------------------------------------

    def variable(self, kind, path):
        """A state value of this kind, recording its parts."""
        k = self.parse(kind)
        if kind.strip("()").startswith("Result "):
            raise Unread("state holds an error value")
        if k[0] == "record":
            return {n: self.variable(t, f"{path}_{n}") for n, t in k[1].items()}
        if k[0] == "cases":
            out, rest, names = {}, TRUE, list(k[1])
            for n in names:
                if n == names[-1]:
                    flag = rest
                else:
                    flag = self.part(f"{path}_is{n}", "Bool")
                    rest = band(rest, bnot(flag))
                out[n] = (flag, [self.variable(t, f"{path}_{n}{i}") for i, t in enumerate(k[1][n])])
            return Var(out)
        if k[0] == "map" and path == "s":
            return Table(self.part("s_in", "Bool"), self.variable(k[2], "s_v"))
        if k[0] == "real":
            raise Unread("Real arithmetic")
        if k[0] in ("seq", "map"):
            raise Unread(f"state holds a {'sequence' if k[0] == 'seq' else 'table beside other values'}")
        return self.part(path, k[0])

    def part(self, path, kind):
        name = f"{re.sub('[^A-Za-z0-9_]', '', path)}_{len(self.state_kinds)}"
        self.state_kinds[name] = "Bool" if kind == "Bool" else "Int"
        return bvar(name) if kind == "Bool" else ivar(name)

    def parts(self, var, v):
        """Pair each state part with its new value."""
        if isinstance(var, dict):
            return {k: w for n in var for k, w in self.parts(var[n], v[n]).items()}
        if isinstance(var, Table):
            return {**self.parts(var.present, v.present), **self.parts(var.value, v.value)}
        if isinstance(var, Var):
            out = {}
            for n, (f, ps) in var.cases.items():
                if f.kind == "bvar":
                    out[f.args[0]] = v.cases[n][0]
                for p, q in zip(ps, v.cases[n][1]):
                    out.update(self.parts(p, q))
            return out
        (name,) = variables(var)
        return {name: v}

    def read(self):
        loop, early = self.loop, self.loop["op"] == "tryFold"
        self.state, item = loop["arguments"] if early else (loop["state"], loop["item"])
        kind = self.kinds[self.state]
        if early and self.parse(kind)[0] == "map":
            raise Unread("a failure for one key stops every key")
        self.state_kinds = {}
        self.dep, self.exits = self.depends()
        var = self.variable(kind, "s")
        self.slots[self.state] = var
        self.slots[item] = Op("x", self.kinds[item])
        out = self.block(loop["body"], TRUE, self.kinds[loop["body"][2]])
        out = self.expand(out, self.kinds[loop["body"][2]])
        failed, fixed = FALSE, {}
        if early:
            failed = out.cases["Err"][0]
            out = out.cases["Ok"][1][0]
        step = self.parts(var, self.expand(out, kind))
        seed = self.get(loop["seed"]) if not self.dep[loop["seed"]] else None
        if isinstance(var, Table):
            # The table may already hold this key.
            start = {n: self.leaf(f"start.{n}", k) for n, k in self.state_kinds.items()}
        else:
            start = self.parts(var, self.expand(seed, kind))
        # A part that never changes is known before the fold starts.
        for n in [n for n, e in step.items() if e in (ivar(n), bvar(n))]:
            fixed[n] = self.leaf(f"fixed.{n}", self.state_kinds.pop(n))
            del step[n], start[n]
        step = {n: replace(e, fixed) for n, e in step.items()}
        failed = replace(failed, fixed)
        if failed is not FALSE:
            fixed = None
            stopped, where = self.part("failed", "Bool"), self.part("failedAt", "Int")
            old = {n: bvar(n) if k == "Bool" else ivar(n) for n, k in self.state_kinds.items()}
            step = {n: ite(bor(stopped, failed), old[n], e) for n, e in step.items()}
            token = self.leaf("element", "Int")
            step |= {
                stopped.args[0]: bor(stopped, failed),
                variables(where).pop(): ite(bor(stopped, bnot(failed)), where, token),
            }
            start |= {stopped.args[0]: FALSE, variables(where).pop(): num(0)}
        if not step:
            raise Unread("the state never changes")
        fold = type("Fold", (), {})()
        fold.state, fold.start, fold.step, fold.answer = self.state_kinds, start, step, num(0)
        used = set().union(*(variables(e) for e in [*step.values(), *start.values()]))
        fold.facts = {n: "Bool" if n in self.bools(step, start) else "Int" for n in sorted(used - fold.state.keys())}
        for p, n in self.names.items():
            if n in used and p.startswith("unread:"):
                raise Unread(re.split("[.#]", p[7:])[0])
        fold.paths = {n: p for p, n in self.names.items() if n in fold.facts}
        fold.keyed = isinstance(var, Table)
        return fold

    @staticmethod
    def bools(*groups):
        found, seen = set(), set()

        def go(e):
            if isinstance(e, tuple):
                for a in e:
                    go(a)
            elif isinstance(e, Node) and id(e) not in seen:
                seen.add(id(e))
                if e.kind == "bvar":
                    found.add(e.args[0])
                for a in e.args:
                    go(a)

        for g in groups:
            for e in g.values():
                go(e)
        return found


class Counter:
    """The built-in reductions, as folds."""

    def __init__(self, what):
        self.state, self.start, self.answer = {"n": "Int"}, {"n": num(0)}, num(0)
        self.keyed = what == "frequencies"
        self.paths = {}
        if what in ("sum", "product"):
            x = ivar("x.item")
            self.step = {"n": add(ivar("n"), x) if what == "sum" else mul(ivar("n"), x)}
            self.start, self.facts = {"n": num(0 if what == "sum" else 1)}, {"x.item": "Int"}
        elif self.keyed:
            self.state["present"], self.start["present"] = "Bool", FALSE
            self.step = {"n": add(ivar("n"), num(1)), "present": TRUE}
            self.facts = {}
        else:
            self.step = {"n": add(ivar("n"), ite(bvar("x.kept"), num(1), num(0)))}
            self.facts = {"x.kept": "Bool"}


def read(graph, at, what, concrete):
    if what in ("sum", "product") and graph["kinds"][at + 1] != "Int":
        raise Unread("Real arithmetic")
    if what.startswith("length of") or what in ("frequencies", "sum", "product"):
        return Counter(what)
    if what == "groupEntries":
        raise Unread("state holds a sequence")
    return Reader(graph, at, concrete).read()

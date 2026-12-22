"""Discover what each chunk of a fold must remember, and how to merge chunks.

A chunk is a function from the state arriving on its left to the state leaving
on its right. The search writes one update in a normal form whose *shape*
depends on the incoming state and whose *numbers* depend only on the chunk.
It composes that shape with one more update and generalises any number that
changed. If the shape stops growing, its numbers are the chunk summary and
composing two shapes is the merge. If it keeps growing, the search declines.

No statistic or merge is listed here. The arithmetic it can reason about is:
polynomials in the state, maxima and minima of linear forms, comparisons of a
linear form with a number, equality tests, and true/false state.
"""

import itertools
import math

import z3


class Decline(Exception):
    pass


# --- Expressions. Interned, so equal expressions are the same object. ---


class Node:
    __slots__ = ("kind", "args", "id")

    def __repr__(self):
        return show(self)


TABLE = {}


def mk(kind, *args):
    key = (kind, args)
    node = TABLE.get(key)
    if node is None:
        node = Node()
        node.kind, node.args, node.id = kind, args, len(TABLE)
        TABLE[key] = node
    return node


TRUE, FALSE = mk("true"), mk("false")


def lin(const, terms):
    terms = tuple(sorted(((a, k) for a, k in terms.items() if k), key=lambda t: t[0].id))
    return mk("lin", const, terms)


def num(n):
    return lin(n, {})


def atom(kind, *args):
    return lin(0, {mk(kind, *args): 1})


def ivar(name):
    return atom("var", name)


def bvar(name):
    return mk("bvar", name)


def constant(e):
    """The integer value of a literal, or None."""
    return e.args[0] if e.kind == "lin" and not e.args[1] else None


def literal(e):
    return e in (TRUE, FALSE) or constant(e) is not None


def add(a, b, k=1):
    terms = dict(a.args[1])
    for t, c in b.args[1]:
        terms[t] = terms.get(t, 0) + k * c
    return lin(a.args[0] + k * b.args[0], terms)


def sub(a, b):
    return add(a, b, -1)


def scale(a, k):
    return lin(a.args[0] * k, {t: c * k for t, c in a.args[1]})


def mul(a, b):
    out = num(a.args[0] * b.args[0])
    out = add(out, lin(0, dict(a.args[1])), b.args[0])
    out = add(out, lin(0, dict(b.args[1])), a.args[0])
    for (s, j), (t, k) in itertools.product(a.args[1], b.args[1]):
        factors = [f for u in (s, t) for f in (u.args if u.kind == "mul" else (u,))]
        product = mk("mul", *sorted(factors, key=lambda f: f.id))
        out = add(out, lin(0, {product: j * k}))
    return out


def imax(a, b, kind="max"):
    gap = constant(sub(a, b))
    if gap is not None:
        return a if (gap >= 0) == (kind == "max") else b
    # A common integer offset moves outside, so equal shapes compare equal.
    shift = min(a.args[0], b.args[0])
    a, b = add(a, num(-shift)), add(b, num(-shift))
    items = set()
    for e in (a, b):
        only = e.args[1][0] if len(e.args[1]) == 1 and e.args[0] == 0 else None
        if only and only[1] == 1 and only[0].kind == kind:
            items |= set(only[0].args)
        else:
            items.add(e)
    return add(atom(kind, *sorted(items, key=lambda n: n.id)), num(shift))


def imin(a, b):
    return imax(a, b, "min")


def floordiv(a, k):
    if k == 1:
        return a
    if constant(a) is not None:
        return num(constant(a) // k)
    return atom("fdiv", a, k)


def quot(a, b):
    x, y = constant(a), constant(b)
    if y == 0:
        raise Decline("division by zero")
    if x is not None and y is not None:
        return num(int(math.copysign(1, x) * math.copysign(1, y)) * (abs(x) // abs(y)))
    if y is None:
        raise Decline("division by a varying number")
    return atom("quot", a, b)


def le0(a):
    c = constant(a)
    if c is not None:
        return TRUE if c <= 0 else FALSE
    g = math.gcd(*(k for _, k in a.args[1]))
    if g > 1:  # g*u + c <= 0 iff u <= floor(-c/g)
        a = lin(-((-a.args[0]) // g), {t: k // g for t, k in a.args[1]})
    if a.args[1][0][1] < 0:  # Choose one of e <= 0 and its negation.
        return bnot(mk("le0", sub(num(1), a)))
    return mk("le0", a)


def eq0(a):
    c = constant(a)
    if c is not None:
        return TRUE if c == 0 else FALSE
    g = math.gcd(*(k for _, k in a.args[1]))
    if a.args[0] % g:
        return FALSE
    if a.args[1][0][1] < 0:
        g = -g
    return mk("eq0", lin(a.args[0] // g, {t: k // g for t, k in a.args[1]}))


def le(a, b):
    return le0(sub(a, b))


def eq(a, b):
    return eq0(sub(a, b))


def bnot(a):
    if a is TRUE:
        return FALSE
    if a is FALSE:
        return TRUE
    return a.args[0] if a.kind == "not" else mk("not", a)


def band(a, b):
    if a is FALSE or b is FALSE or a is bnot(b):
        return FALSE
    if a is TRUE or a is b:
        return b
    if b is TRUE:
        return a
    items = {n for e in (a, b) for n in (e.args if e.kind == "and" else (e,))}
    if any(bnot(n) in items for n in items):
        return FALSE
    return mk("and", *sorted(items, key=lambda n: n.id))


def bor(a, b):
    return bnot(band(bnot(a), bnot(b)))


def ite(c, a, b):
    if c is TRUE or a is b:
        return a
    if c is FALSE:
        return b
    if c.kind == "not":
        return ite(c.args[0], b, a)
    if c.kind == "bvar":  # Inside each branch the flag is known.
        name = c.args[0]
        if name in variables(a):
            a = replace(a, {name: TRUE})
        if name in variables(b):
            b = replace(b, {name: FALSE})
        if a is b:
            return a
    if a.kind != "lin":
        if a is TRUE:
            return bor(c, b)
        if a is FALSE:
            return band(bnot(c), b)
        if b is TRUE:
            return bor(bnot(c), a)
        if b is FALSE:
            return band(c, a)
        return mk("bite", c, a, b)
    a, b = assume(a, c, TRUE), assume(b, c, FALSE)
    if a is b:
        return a
    shared = {t: k for t, k in a.args[1] if (t, k) in b.args[1]}
    common = lin(b.args[0], shared)
    return add(atom("ite", c, sub(a, common), sub(b, common)), common)


def assume(e, c, value):
    """Drop choices on a condition already decided."""
    out = e
    for t, k in e.args[1]:
        if t.kind == "ite" and t.args[0] is c:
            out = add(add(out, lin(0, {t: k}), -1), t.args[1 if value is TRUE else 2], k)
    return out


def rebuild(e, leaf, memo):
    """Replace variables and simplify again."""
    if e.id in memo:
        return memo[e.id]
    go = lambda a: rebuild(a, leaf, memo)
    k, args = e.kind, e.args
    if k == "lin":
        out = num(args[0])
        for t, c in args[1]:
            out = add(out, go(t), c)
    elif k in ("var", "bvar"):
        out = leaf(e)
    elif k == "mul":
        out = num(1)
        for a in args:
            out = mul(out, go(a))
    elif k in ("max", "min"):
        out = go(args[0])
        for a in args[1:]:
            out = imax(out, go(a), k)
    elif k in ("ite", "bite"):
        out = ite(go(args[0]), go(args[1]), go(args[2]))
    elif k == "fdiv":
        out = floordiv(go(args[0]), args[1])
    elif k == "quot":
        out = quot(go(args[0]), go(args[1]))
    elif k == "le0":
        out = le0(go(args[0]))
    elif k == "eq0":
        out = eq0(go(args[0]))
    elif k == "not":
        out = bnot(go(args[0]))
    elif k == "and":
        out = TRUE
        for a in args:
            out = band(out, go(a))
    else:
        out = e
    memo[e.id] = out
    return out


def replace(e, env):
    def leaf(v):
        name = v.args[0]
        if name in env:
            return env[name]
        return v if v.kind == "bvar" else lin(0, {v: 1})

    return rebuild(e, leaf, {})


def variables(e, seen=None):
    seen = {} if seen is None else seen
    if e.id not in seen:
        seen[e.id] = {e.args[0]} if e.kind in ("var", "bvar") else set()
        parts = [t for t, _ in e.args[1]] if e.kind == "lin" else e.args
        for a in parts:
            if isinstance(a, Node):
                seen[e.id] |= variables(a, seen)
    return seen[e.id]


def evaluate(e, env, memo=None):
    memo = {} if memo is None else memo
    if e.id in memo:
        return memo[e.id]
    go = lambda a: evaluate(a, env, memo)
    k, a = e.kind, e.args
    if k == "lin":
        v = a[0] + sum(c * go(t) for t, c in a[1])
    elif k in ("var", "bvar"):
        v = env[a[0]]
    elif k in ("ite", "bite"):
        v = go(a[1]) if go(a[0]) else go(a[2])
    elif k == "mul":
        v = math.prod(go(t) for t in a)
    elif k in ("max", "min"):
        v = (max if k == "max" else min)(go(t) for t in a)
    elif k == "fdiv":
        v = go(a[0]) // a[1]
    elif k == "quot":
        x, y = go(a[0]), go(a[1])
        v = abs(x) // abs(y) * (1 if (x < 0) == (y < 0) else -1)
    elif k == "le0":
        v = go(a[0]) <= 0
    elif k == "eq0":
        v = go(a[0]) == 0
    elif k == "not":
        v = not go(a[0])
    elif k == "and":
        v = all(go(t) for t in a)
    else:
        v = k == "true"
    memo[e.id] = v
    return v


def show(e):
    k, a = e.kind, e.args
    if k == "lin":
        parts = [f"{'' if c == 1 else f'{c}*'}{show(t)}" for t, c in a[1]]
        if a[0] or not parts:
            parts.append(str(a[0]))
        return parts[0] if len(parts) == 1 else "(" + " + ".join(parts) + ")"
    if k in ("var", "bvar"):
        return str(a[0])
    if k in ("true", "false"):
        return k
    return f"{k}({', '.join(show(t) if isinstance(t, Node) else str(t) for t in a)})"


def to_z3(e, memo):
    if e.id in memo:
        return memo[e.id]
    go = lambda a: to_z3(a, memo)
    k, a = e.kind, e.args
    if k == "lin":
        v = z3.IntVal(a[0])
        for t, c in a[1]:
            v = v + c * go(t)
    elif k == "var":
        v = z3.Int(str(a[0]))
    elif k == "bvar":
        v = z3.Bool(str(a[0]))
    elif k in ("ite", "bite"):
        v = z3.If(go(a[0]), go(a[1]), go(a[2]))
    elif k in ("max", "min"):
        v = go(a[0])
        for t in a[1:]:
            t = go(t)
            v = z3.If(v >= t if k == "max" else v <= t, v, t)
    elif k == "mul":
        v = go(a[0])
        for t in a[1:]:
            v = v * go(t)
    elif k == "fdiv":
        v = go(a[0]) / a[1]
    elif k == "le0":
        v = go(a[0]) <= 0
    elif k == "eq0":
        v = go(a[0]) == 0
    elif k == "not":
        v = z3.Not(go(a[0]))
    elif k == "and":
        v = z3.And(*map(go, a))
    elif k in ("true", "false"):
        v = z3.BoolVal(k == "true")
    else:
        v = z3.Int(f"opaque{e.id}")
    memo[e.id] = v
    return v


def same(a, b, given=()):
    """Prove two expressions equal. A timeout counts as no."""
    if a is b:
        return True
    memo = {}
    solver = z3.Solver()
    solver.add(*(to_z3(e, memo) for e in given))
    solver.set("timeout", 300)
    solver.add(to_z3(a, memo) != to_z3(b, memo))
    return solver.check() == z3.unsat


# --- Shapes. A tree of tests on the incoming state, with one leaf per case.
#
# Leaf ("bool", e)
# Leaf ("poly", ((monomial, e), ...)): a monomial is a tuple of state names.
# Leaf ("lat", ((forms, present, ((form, e), ...)), ...)): the largest of the
#   present terms, each the smallest of form + e. A form is ((name, coeff), ...).
# Node ("node", key, threshold, yes, no)


def poly(coeffs):
    return ("poly", tuple(sorted((m, e) for m, e in coeffs.items() if constant(e) != 0)))


def poly_key(item):
    return item[0]


def lat(terms):
    items = [
        (forms, flag, tuple((f, lits[f]) for f in forms))
        for forms, (flag, lits) in sorted(terms.items(), key=lambda t: t[0])
        if flag is not FALSE
    ]
    if len(items) == 1 and items[0][1] is TRUE and len(items[0][0]) == 1:
        form, e = items[0][2][0]
        return from_form(form, e)
    return ("lat", tuple(items))


def from_form(form, e):
    out = {((name,)): num(k) for name, k in form}
    out[()] = e
    return poly(out)


def as_lat(leaf):
    if leaf[0] == "lat":
        return {forms: (flag, dict(lits)) for forms, flag, lits in leaf[1]}
    form, rest = [], num(0)
    for m, e in leaf[1]:
        if m == ():
            rest = e
        elif len(m) == 1 and constant(e) is not None:
            form.append((m[0], constant(e)))
        else:
            raise Decline("a maximum or comparison of something not linear in the state")
    form = tuple(form)
    return {(form,): (TRUE, {form: rest})}


def as_poly(leaf):
    if leaf[0] != "poly":
        raise Decline("a product or nonlinear use of a maximum")
    return dict(leaf[1])


class Shapes:
    """Shape operations. `order` picks how to join different linear forms:
    as optional terms of a maximum, or as 0/1 coefficients of a polynomial."""

    def __init__(self, order, fixed):
        self.order, self.fixed = order, fixed

    # Trees

    def atom_key(self, kind, form, threshold):
        c = constant(threshold)
        if self.fixed and c is not None:
            return (kind + "c", form, c)
        return (kind, form, 0)

    def node(self, key, threshold, yes, no):
        return yes if yes == no else ("node", key, threshold, yes, no)

    def follow(self, tree, key, threshold, yes):
        """Branch of a tree once one test is known, using any other test of
        the same value whose threshold is a known distance away."""
        if tree[0] != "node":
            return tree
        _, k, t, a, b = tree
        go = lambda x: self.follow(x, key, threshold, yes)
        if key[0] != "is" and k[0] == key[0] and k[1] == key[1]:
            gap = constant(sub(t, threshold))
            if gap is not None:
                if key[0].startswith("eq"):
                    if yes:
                        return go(a if gap == 0 else b)
                    if gap == 0:
                        return go(b)
                elif yes and gap >= 0:
                    return go(a)
                elif not yes and gap <= 0:
                    return go(b)
        return self.node(k, t, go(a), go(b))

    def apply(self, f, *trees):
        """Combine trees leaf by leaf. `f` returns a leaf or a tree."""
        nodes = [t for t in trees if t[0] == "node"]
        if not nodes:
            return f(*trees)
        key = min(t[1] for t in nodes)
        thresholds = []
        for t in nodes:
            if t[1] == key and t[2] not in thresholds:
                thresholds.append(t[2])

        def branch(choice):
            picked = [
                (t[3] if choice[thresholds.index(t[2])] else t[4])
                if t[0] == "node" and t[1] == key
                else t
                for t in trees
            ]
            return self.apply(f, *picked)

        if key[0] == "is":
            return self.choose(key, TRUE, branch([True]), branch([False]))
        gaps = [constant(sub(t, thresholds[0])) for t in thresholds]
        if None not in gaps:
            # The order of the thresholds is known, so test the lowest first.
            low = thresholds[gaps.index(min(gaps))]
            yes, no = (
                self.apply(f, *(self.follow(t, key, low, side) for t in trees))
                for side in (True, False)
            )
            return self.choose(key, low, yes, no)

        if len(thresholds) > 2:
            raise Decline("one state value is compared with several chunk values")
        p, q = thresholds
        both, neither = branch([True, True]), branch([False, False])
        only_p, only_q = branch([True, False]), branch([False, True])
        if key[0] == "le":
            # q < value <= p holds only p; p < value <= q holds only q.
            def limit(middle):
                if middle == both:
                    return imax(p, q)
                if middle == neither:
                    return imin(p, q)
                raise Decline("one state value is compared with several chunk values")

            if both == neither == only_p == only_q:
                return both
            return self.choose(key, ite(le(p, q), limit(only_q), limit(only_p)), both, neither)
        if only_p == neither:
            return self.choose(key, q, self.when(eq(p, q), both, only_q), neither)
        if only_q == neither:
            return self.choose(key, p, self.when(eq(p, q), both, only_p), neither)
        raise Decline("one state value is matched against several chunk values")

    def choose(self, key, threshold, yes, no):
        if yes == no:
            return yes
        test = ("node", key, threshold, ("bool", TRUE), ("bool", FALSE))
        return self.select(test, yes, no)

    def select(self, test, yes, no):
        """if test then yes else no, keeping tests in order."""
        def after(t, may_repeat):
            if t[0] != "node" or test[1] < t[1]:
                return True
            if not may_repeat or t[1] != test[1] or test[1][0] == "is":
                return False
            gap = constant(sub(t[2], test[2]))
            return gap is not None and gap > 0

        if test[0] == "node" and after(yes, False) and after(no, True):
            if test[3] == ("bool", TRUE) and test[4] == ("bool", FALSE):
                return self.node(test[1], test[2], yes, no)
        return self.apply(lambda c, a, b: self.when(c[1], a, b), test, yes, no)

    # Leaves

    def when(self, c, a, b):
        """Choice made by the chunk, not by the incoming state."""
        if c is TRUE or a == b:
            return a
        if c is FALSE:
            return b
        if a[0] == "node" or b[0] == "node":
            return self.apply(lambda x, y: self.when(c, x, y), a, b)
        if a[0] == "bool":
            return ("bool", ite(c, a[1], b[1]))
        if a[0] == b[0] == "poly":
            x, y = dict(a[1]), dict(b[1])
            linear = lambda p: {m: e for m, e in p.items() if m}
            if not self.order or linear(x) == linear(y):
                keys = x.keys() | y.keys()
                return poly({m: ite(c, x.get(m, num(0)), y.get(m, num(0))) for m in keys})
        x, y, out = as_lat(a), as_lat(b), {}
        for forms in x.keys() | y.keys():
            p, u = x.get(forms, (FALSE, None))
            q, v = y.get(forms, (FALSE, None))
            u, v = u or v, v or u
            out[forms] = (ite(c, p, q), {f: ite(c, u[f], v[f]) for f in forms})
        return lat(out)

    def union(self, terms):
        """Largest of several terms (forms, flag, literals)."""
        out = {}
        for forms, flag, lits in terms:
            if flag is FALSE:
                continue
            if forms not in out:
                out[forms] = (flag, lits)
                continue
            p, u = out[forms]
            differ = [f for f in forms if u[f] is not lits[f]]
            if len(differ) > 1:
                raise Decline("two limits that cannot be combined")
            joined = dict(u)
            for f in differ:
                a, b = u[f], lits[f]
                joined[f] = ite(p, ite(flag, imax(a, b), a), b)
            out[forms] = (bor(p, flag), joined)
        return lat(out)

    def maximum(self, a, b):
        terms = [(f, *t) for leaf in (a, b) for f, t in as_lat(leaf).items()]
        return self.union(terms)

    def meet(self, one, two):
        """Terms of the smaller of two lattice values."""
        for (f, (p, u)), (g, (q, v)) in itertools.product(one.items(), two.items()):
            lits = dict(u)
            for k, e in v.items():
                lits[k] = imin(lits[k], e) if k in lits else e
            yield tuple(sorted(lits)), band(p, q), lits

    def minimum(self, a, b):
        return self.union(self.meet(as_lat(a), as_lat(b)))

    def plus(self, a, b):
        if a[0] == b[0] == "poly":
            out = as_poly(a)
            for m, e in b[1]:
                out[m] = add(out.get(m, num(0)), e)
            return poly(out)
        terms = []
        for (_, (p, u)), (_, (q, v)) in itertools.product(
            as_lat(a).items(), as_lat(b).items()
        ):
            lits = {}
            for (f, x), (g, y) in itertools.product(u.items(), v.items()):
                form = dict(f)
                for name, k in g:
                    form[name] = form.get(name, 0) + k
                form = tuple(sorted((n, k) for n, k in form.items() if k))
                e = add(x, y)
                lits[form] = imin(lits[form], e) if form in lits else e
            terms.append((tuple(sorted(lits)), band(p, q), lits))
        return self.union(terms)

    def times(self, a, k):
        """Multiply by an integer literal."""
        if a[0] == "poly":
            return poly({m: scale(e, k) for m, e in a[1]})
        if k == 0:
            return poly({})
        by = lambda lits, k: {
            tuple((n, c * k) for n, c in f): scale(e, k) for f, e in lits.items()
        }
        if k > 0:
            return self.union(
                (tuple(sorted(by(u, k))), p, by(u, k)) for p, u in as_lat(a).values()
            )
        # -max(min ...) = min(max ...)
        out = None
        for p, u in as_lat(a).values():
            if p is not TRUE:
                raise Decline("the negative of an optional maximum")
            flipped = self.union(((f,), TRUE, {f: e}) for f, e in by(u, k).items())
            out = flipped if out is None else self.minimum(out, flipped)
        return out

    def product(self, a, b):
        for x, y in ((a, b), (b, a)):
            k = constant(dict(x[1]).get((), num(0))) if x[0] == "poly" else None
            if k is not None and x == poly({(): num(k)}):
                return self.times(y, k)
        out = {}
        for (m, d), (n, e) in itertools.product(as_poly(a).items(), as_poly(b).items()):
            key = tuple(sorted(m + n))
            if len(key) > 4:
                raise Decline("the degree in the state keeps growing")
            out[key] = add(out.get(key, num(0)), mul(d, e))
        return poly(out)

    def at_most(self, form, e):
        """Tree for form + e <= 0."""
        if not form:
            return ("bool", le0(e))
        g = math.gcd(*(k for _, k in form))
        if form[0][1] < 0:  # -v + e <= 0 iff not (v <= e - 1)
            flipped = tuple((n, -k) for n, k in form)
            return self.negate(self.at_most(flipped, sub(num(1), e)))
        form = tuple((n, k // g) for n, k in form)
        limit = floordiv(scale(e, -1), g)
        key = self.atom_key("le", form, limit)
        return ("node", key, limit, ("bool", TRUE), ("bool", FALSE))

    def negate(self, t):
        return self.apply(lambda a: ("bool", bnot(a[1])), t)

    def both(self, a, b):
        return self.select(a, b, ("bool", FALSE))

    def either(self, a, b):
        return self.select(a, ("bool", TRUE), b)

    def nonpositive(self, leaf):
        out = ("bool", TRUE)
        for flag, lits in as_lat(leaf).values():
            some = ("bool", bnot(flag))
            for form, e in lits.items():
                some = self.either(some, self.at_most(form, e))
            out = self.both(out, some)
        return out

    def zero(self, leaf):
        if leaf[0] == "poly":
            ((forms, (_, lits)),) = as_lat(leaf).items()
            form, e = forms[0], lits[forms[0]]
            if not form:
                return ("bool", eq0(e))
            g = math.gcd(*(k for _, k in form))
            if g == 1:
                if form[0][1] < 0:
                    form, e = tuple((n, -k) for n, k in form), scale(e, -1)
                target = scale(e, -1)
                key = self.atom_key("eq", form, target)
                return ("node", key, target, ("bool", TRUE), ("bool", FALSE))
        return self.both(self.nonpositive(leaf), self.nonnegative(leaf))

    def nonnegative(self, leaf):
        out = ("bool", FALSE)
        for flag, lits in as_lat(leaf).values():
            every = ("bool", flag)
            for form, e in lits.items():
                flipped = tuple((n, -k) for n, k in form)
                every = self.both(every, self.at_most(flipped, scale(e, -1)))
            out = self.either(out, every)
        return out

    # Expressions whose variables may stand for shapes

    def shape(self, e, env, memo):
        """Normal form of an expression. `env` maps state names to shapes."""
        if e.id in memo:
            return memo[e.id]
        if not variables(e) & env.keys():
            out = poly({(): e}) if e.kind in NUMERIC else ("bool", e)
            if e.kind in NUMERIC and e.kind != "lin":
                out = poly({(): lin(0, {e: 1})})
            memo[e.id] = out
            return out
        go = lambda a: self.shape(a, env, memo)
        k, a = e.kind, e.args
        if k == "lin":
            out = poly({(): num(a[0])})
            for t, c in a[1]:
                part = self.apply(lambda x, c=c: self.times(x, c), go(t))
                out = self.apply(self.plus, out, part)
        elif k in ("var", "bvar"):
            out = env[a[0]]
        elif k == "mul":
            out = go(a[0])
            for t in a[1:]:
                out = self.apply(self.product, out, go(t))
        elif k in ("max", "min"):
            f = self.maximum if k == "max" else self.minimum
            out = go(a[0])
            for t in a[1:]:
                out = self.apply(f, out, go(t))
        elif k in ("ite", "bite"):
            out = self.select(go(a[0]), go(a[1]), go(a[2]))
        elif k == "le0":
            out = self.apply(self.nonpositive, go(a[0]))
        elif k == "eq0":
            out = self.apply(self.zero, go(a[0]))
        elif k == "not":
            out = self.negate(go(a[0]))
        elif k == "and":
            out = go(a[0])
            for t in a[1:]:
                out = self.both(out, go(t))
        else:
            raise Decline(f"{k} of a running value")
        memo[e.id] = out
        return out

    def compose(self, tree, env):
        """Shape of `tree` after its state has passed through `env`."""
        if tree[0] == "node":
            _, key, threshold, yes, no = tree
            if key[0] == "is":
                test = env[key[1]]
            else:
                value = self.shape_form(key[1], scale(threshold, -1), env)
                f = self.nonpositive if key[0].startswith("le") else self.zero
                test = self.apply(f, value)
            return self.select(test, self.compose(yes, env), self.compose(no, env))
        if tree[0] == "bool":
            return tree
        if tree[0] == "poly":
            out = poly({})
            for m, e in tree[1]:
                part = poly({(): e})
                for name in m:
                    part = self.apply(self.product, part, env[name])
                out = self.apply(self.plus, out, part)
            return out
        out = None
        for _, flag, lits in tree[1]:
            term = None
            for form, e in lits:
                value = self.shape_form(form, e, env)
                term = value if term is None else self.apply(self.minimum, term, value)
            masked = self.apply(lambda t, flag=flag: self.mask(t, flag), term)
            out = masked if out is None else self.apply(self.maximum, out, masked)
        return out

    def mask(self, leaf, flag):
        """A term that is present only under `flag`. Never simplified to a
        plain number, so an absent term cannot be read as one."""
        items = as_lat(leaf).items()
        return ("lat", tuple((f, band(p, flag), tuple(u.items())) for f, (p, u) in items))

    def shape_form(self, form, e, env):
        out = poly({(): e})
        for name, k in form:
            part = self.apply(lambda x, k=k: self.times(x, k), env[name])
            out = self.apply(self.plus, out, part)
        return out

    # Templates

    def join(self, a, b, f, path, before=None):
        """Walk two shapes together. `f(path, x, y, kind)` gives each number.
        None marks a number that cannot matter because its term is absent."""
        if a[0] == "node" or b[0] == "node":
            key = min(t[1] for t in (a, b) if t[0] == "node")
            parts = lambda t: t[2:] if t[0] == "node" and t[1] == key else (None, t, t)
            (p, ay, an), (q, by, bn) = parts(a), parts(b)
            if key[0] in ("is", "eqc", "lec"):
                threshold = p if p is not None else q
            else:
                if before and before[0] == key:
                    # A missing test cannot matter. Place it so that the order
                    # of the two thresholds stays known.
                    _, p0, q0 = before
                    gap = lambda new, old: None if None in (new, old) else constant(sub(new, old))
                    if p is None and p0 is not None and gap(q, q0) is not None:
                        p = add(p0, num(gap(q, q0)))
                    if q is None and q0 is not None and gap(p, p0) is not None:
                        q = add(q0, num(gap(p, p0)))
                threshold = f(path + (key,), p, q, "int")
            yes = self.join(ay, by, f, path + (key, True))
            no = self.join(an, bn, f, path + (key, False), (key, p, q))
            return ("node", key, threshold, yes, no)
        if a[0] == "bool":
            return ("bool", f(path, a[1], b[1], "bool"))
        if a[0] == b[0] == "poly":
            x, y = dict(a[1]), dict(b[1])
            linear = lambda p: {m: e for m, e in p.items() if m}
            if not self.order or linear(x) == linear(y):
                keys = sorted(x.keys() | y.keys() | {()})
                zero = num(0)
                out = {m: f(path + (m,), x.get(m, zero), y.get(m, zero), "int") for m in keys}
                return ("poly", tuple((m, e) for m, e in out.items() if constant(e) != 0))
        x, y, out = as_lat(a), as_lat(b), []
        for forms in sorted(x.keys() | y.keys()):
            p, u = x.get(forms, (FALSE, None))
            q, v = y.get(forms, (FALSE, None))
            absent = dict.fromkeys(forms)
            u, v = u or absent, v or absent
            flag = f(path + (forms,), p, q, "bool")
            lits = tuple((g, f(path + (forms, g), u[g], v[g], "int")) for g in forms)
            out.append((forms, flag, lits))
        return ("lat", tuple(out))


NUMERIC = {"lin", "var", "mul", "max", "min", "ite", "fdiv", "quot"}


# --- Search ---


def extremum(c, x, y, given):
    """`if c then x else y` as a maximum or minimum, perhaps under part of c."""
    if c.kind == "not":
        return extremum(c.args[0], y, x, given)
    for part in (c, *(c.args if c.kind == "and" else ())):
        rest = [t for t in c.args if t is not part] if part is not c else []
        for pick in (imax(x, y), imin(x, y)):
            if same(ite(part, x, y), pick, given):
                for t in rest:
                    pick = ite(t, pick, y)
                return pick
    return None


def recognise(e, state, memo, given=()):
    """Rewrite `if` as a maximum or minimum wherever that is provably equal."""
    if e.id in memo:
        return memo[e.id]
    go = lambda a: recognise(a, state, memo, given)
    k, a = e.kind, e.args
    if k == "lin":
        out = num(a[0])
        for t, c in a[1]:
            out = add(out, go(t), c)
    elif k == "ite" and variables(a[0]) & state:
        c, x, y = map(go, a)
        out = extremum(c, x, y, given) or ite(c, x, y)
    elif k == "var":
        out = lin(0, {e: 1})
    elif k in ("bvar", "true", "false"):
        out = e
    elif k in ("ite", "bite"):
        out = ite(*map(go, a))
    elif k in ("max", "min"):
        out = go(a[0])
        for t in a[1:]:
            out = imax(out, go(t), k)
    elif k == "mul":
        out = num(1)
        for t in a:
            out = mul(out, go(t))
    elif k == "le0":
        out = le0(go(a[0]))
    elif k == "eq0":
        out = eq0(go(a[0]))
    elif k == "not":
        out = bnot(go(a[0]))
    elif k == "and":
        out = TRUE
        for t in a:
            out = band(out, go(t))
    elif k == "quot":
        out = quot(go(a[0]), a[1])
    else:
        out = e
    memo[e.id] = out
    return out


class Summary:
    """names: the numbers kept. first: their values for one element x.
    push: after one more element. merge: for left l and right r.
    effect: outgoing state from incoming state. empty: whether the empty
    chunk is one of these, or needs a separate marker."""

    def __init__(self, **fields):
        self.__dict__.update(fields)


LIMIT = 24


def attempt(step, state, ops, from_identity):
    """step maps each state name to an expression in the state and x."""
    identity = {
        n: ("node", ("is", n, 0), TRUE, ("bool", TRUE), ("bool", FALSE))
        if kind == "Bool"
        else poly({(n,): num(1)})
        for n, kind in state.items()
    }
    memo = {}
    once = {n: ops.shape(step[n], identity, memo) for n in state}
    kinds, names = {}, {}

    def generalise(path, a, b, kind):
        """Numbers that have always been equal share one name."""
        if a is None and literal(b) or a is b and literal(a):
            return b
        if b is None and literal(a):
            return a
        shift = 0
        if kind == "int":  # Numbers a constant apart share a name too.
            shift = (a if a is not None else b).args[0]
            a, b = (None if e is None else sub(e, num(shift)) for e in (a, b))
        name = names.setdefault((a, b), f"p{len(names)}")
        kinds[name] = kind
        return bvar(name) if kind == "bool" else add(ivar(name), num(shift))

    shape = identity if from_identity else {
        n: ops.join(t, t, generalise, (n,)) for n, t in once.items()
    }
    def widen(value):
        """Generalise the shape to cover `value`. False if it already does."""
        nonlocal shape, names
        names = {}
        wider = {n: ops.join(shape[n], value[n], generalise, (n,)) for n in state}
        if len(names) > LIMIT:
            raise Decline("the numbers to remember keep growing")
        changed = wider != shape
        shape = wider
        return changed

    def sided(side):
        env = {p: bvar(f"{side}.{p}") if kinds[p] == "bool" else ivar(f"{side}.{p}") for p in used()}
        return {n: rename_tree(t, env) for n, t in shape.items()}

    used = lambda: sorted({v for t in shape.values() for v in tree_names(t)})
    for _ in range(20):
        longer = {n: ops.compose(once[n], shape) for n in state}
        if widen(longer):
            continue
        lefts, rights = sided("l"), sided("r")
        pair = {n: ops.compose(rights[n], lefts) for n in state}
        if not widen(pair):
            break
    else:
        raise Decline("the numbers to remember keep growing")

    def read(value):
        """Numbers that make the final shape equal to `value`."""
        found = {}

        def note(path, a, b, kind):
            v = variables(a)
            if v:
                if b is not None:
                    found[next(iter(v))] = sub(b, num(a.args[0])) if kind == "int" else b
            elif b is not None and a is not b:
                raise Decline("internal: shape does not cover its own step")
            return a

        for n in state:
            if ops.join(shape[n], value[n], note, (n,)) != shape[n]:
                raise Decline("internal: shape does not cover its own step")
        for p in used():
            found.setdefault(p, FALSE if kinds[p] == "bool" else num(0))
        return found


    first = read(identity if from_identity else once)
    push = read(longer)
    merge = read(pair)
    return reduce_names(shape, first, push, merge, kinds, used(), from_identity)


def tree_names(t):
    if t[0] == "node":
        return variables(t[2]) | tree_names(t[3]) | tree_names(t[4])
    if t[0] == "bool":
        return variables(t[1])
    if t[0] == "poly":
        return set().union(*(variables(e) for _, e in t[1]))
    return set().union(*(variables(p).union(*(variables(e) for _, e in u)) for _, p, u in t[1]))


def rename_tree(t, env):
    go = lambda e: replace(e, env)
    if t[0] == "node":
        return ("node", t[1], go(t[2]), rename_tree(t[3], env), rename_tree(t[4], env))
    if t[0] == "bool":
        return ("bool", go(t[1]))
    if t[0] == "poly":
        return ("poly", tuple((m, go(e)) for m, e in t[1]))
    return ("lat", tuple((f, go(p), tuple((g, go(e)) for g, e in u)) for f, p, u in t[1]))


def reduce_names(shape, first, push, merge, kinds, used, from_identity):
    """Drop numbers that never change, or always differ by a constant, and
    flags that always agree or always disagree."""
    known = {p: first[p] for p in used if literal(first[p])}
    while True:
        bad = [p for p in known if replace(push[p], known) is not known[p]]
        if not bad:
            break
        for p in bad:
            del known[p]
    rest = [p for p in used if p not in known]
    var = lambda p: bvar(p) if kinds[p] == "bool" else ivar(p)
    link = {}  # number -> (leader, how to compute it from the leader)

    def relation(p, q):
        """How first[p] follows from first[q], or None."""
        if kinds[p] != kinds[q]:
            return None
        if kinds[p] == "int":
            gap = constant(sub(first[p], first[q]))
            return None if gap is None else (lambda e: add(e, num(gap)))
        if same(first[p], first[q]):
            return lambda e: e
        return bnot if same(first[p], bnot(first[q])) else None

    def attach(p, leaders):
        for q in leaders:
            f = relation(p, q)
            if f:
                link[p] = (q, f)
                return
        link[p] = (p, lambda e: e)
        leaders.append(p)

    leaders = []
    for p in rest:
        attach(p, leaders)
    while True:
        env = dict(known) | {p: f(var(q)) for p, (q, f) in link.items()}
        after = {p: replace(push[p], env) for p in rest}
        split = [p for p in rest if link[p][0] != p and not same(after[p], link[p][1](after[link[p][0]]))]
        if not split:
            break
        fresh = []
        for p in split:
            attach(p, fresh)
    keep = [p for p in rest if link[p][0] == p]
    both = {}
    for side in "lr":
        swap = {q: bvar(f"{side}.{q}") if kinds[q] == "bool" else ivar(f"{side}.{q}") for q in keep}
        both |= {f"{side}.{p}": replace(e, swap) for p, e in env.items()}
    out = Summary(
        names=keep,
        kinds={p: kinds[p] for p in keep},
        effect={n: rename_tree(t, env) for n, t in shape.items()},
        first={p: first[p] for p in keep},
        push={p: after[p] for p in keep},
        merge={p: replace(merge[p], both) for p in keep},
        empty=from_identity,
    )
    out.facts = invariants(out)
    return out


def invariants(found):
    """Facts "a or b" about the kept flags that every operation preserves.
    Start from all of them and remove any that some operation breaks."""
    flags = [bvar(p) for p in found.names if found.kinds[p] == "bool"]
    facts = [
        bor(a, b)
        for p, q in itertools.combinations(flags, 2)
        for a in (p, bnot(p))
        for b in (q, bnot(q))
    ]
    swap = lambda side: {
        p: bvar(f"{side}.{p}") if found.kinds[p] == "bool" else ivar(f"{side}.{p}")
        for p in found.names
    }
    left, right = swap("l"), swap("r")

    def broken(assumed, values):
        memo, solver = {}, z3.Solver()
        solver.set("timeout", 1000)
        solver.add(*(to_z3(e, memo) for e in assumed))
        out = set()
        for f in facts:
            solver.push()
            solver.add(z3.Not(to_z3(replace(f, values), memo)))
            if solver.check() != z3.unsat:
                out.add(f)
            solver.pop()
        return out

    while facts:
        bad = broken([], found.first) | broken(facts, found.push)
        bad |= broken([replace(f, s) for f in facts for s in (left, right)], found.merge)
        if not bad:
            break
        facts = [f for f in facts if f not in bad]
    return facts


def tree_expr(t, state):
    """A shape as an ordinary expression in the state and the kept numbers."""
    var = lambda n: bvar(n) if state[n] == "Bool" else ivar(n)
    form_expr = lambda form, e: add(
        e, lin(0, {mk("var", n): k for n, k in form})
    )
    if t[0] == "node":
        _, key, threshold, yes, no = t
        if key[0] == "is":
            test = var(key[1])
        else:
            value = form_expr(key[1], scale(threshold, -1))
            test = le0(value) if key[0].startswith("le") else eq0(value)
        return ite(test, tree_expr(yes, state), tree_expr(no, state))
    if t[0] == "bool":
        return t[1]
    if t[0] == "poly":
        out = num(0)
        for m, e in t[1]:
            for n in m:
                e = mul(e, var(n))
            out = add(out, e)
        return out
    flag, value = FALSE, num(0)
    for _, p, lits in t[1]:
        smallest = None
        for form, e in lits:
            e = form_expr(form, e)
            smallest = e if smallest is None else imin(smallest, e)
        value = ite(flag, ite(p, imax(value, smallest), value), smallest)
        flag = bor(flag, p)
    return value


class Model:
    """The program the search works on. `decode` gives each source state value
    from the model state, and `facts` hold in every state it reaches."""


def outcomes(e):
    """Integers an expression can take if every leaf is a literal."""
    if constant(e) is not None:
        return {constant(e)}
    if e.kind == "lin" and len(e.args[1]) == 1 and e.args[1][0][0].kind == "ite":
        c, (t, k) = e.args[0], e.args[1][0]
        parts = [outcomes(t.args[1]), outcomes(t.args[2])]
        if None not in parts:
            return {c + k * v for part in parts for v in part}
    return None


def small_counters(fold):
    """Integer state that only ever takes a few literal values."""
    out = {}
    for n, kind in fold.state.items():
        if kind != "Int" or constant(fold.start[n]) is None:
            continue
        seen, todo = set(), {constant(fold.start[n])}
        while todo and len(seen) <= 8:
            v = todo.pop()
            seen.add(v)
            found = outcomes(replace(fold.step[n], {n: num(v)}))
            if found is None:
                break
            todo |= found - seen
        else:
            if len(seen) <= 8:
                out[n] = sorted(seen)
    return out


def model(fold):
    m = Model()
    counters = small_counters(fold)
    m.state, m.start, m.decode, coded = {}, {}, {}, {}
    for n, kind in fold.state.items():
        if n not in counters:
            m.state[n], m.start[n] = kind, fold.start[n]
            m.decode[n] = bvar(n) if kind == "Bool" else ivar(n)
            continue
        *some, last = counters[n]
        value = num(last)
        for i, v in reversed(list(enumerate(some))):
            flag = f"{n}.is{i}"
            m.state[flag] = "Bool"
            m.start[flag] = TRUE if constant(fold.start[n]) == v else FALSE
            coded[flag] = (n, v)
            value = ite(bvar(flag), num(v), value)
        m.decode[n] = value
    m.step = {}
    for n in m.state:
        source, v = coded.get(n, (n, None))
        e = replace(fold.step[source], m.decode)
        m.step[n] = e if v is None else eq(e, num(v))
    m.answer = replace(fold.answer, m.decode)
    simplify = lambda facts: {
        n: recognise(e, set(m.state), memo, facts) for memo in [{}] for n, e in m.step.items()
    }
    m.facts = reachable_facts(m)
    best = simplify(m.facts)
    # Keep only facts the simplification needs, so there is less to prove.
    for f in list(m.facts):
        fewer = [g for g in m.facts if g is not f]
        if simplify(fewer) == best and reachable_facts(m, fewer) == fewer:
            m.facts = fewer
    m.step = best
    return m


def reachable_facts(m, facts=None):
    """Simple comparisons that hold at the start and after every update."""
    if facts is not None:
        return preserved(m, facts)
    ints = [ivar(n) for n, k in m.state.items() if k == "Int"]
    flags = [bvar(n) for n, k in m.state.items() if k == "Bool"]
    marks = {constant(m.start[n]) for n, k in m.state.items() if k == "Int"} - {None} | {0}
    facts = [le(a, b) for a, b in itertools.permutations(ints, 2)]
    facts += [f for a in ints for c in marks for f in (le(a, num(c)), le(num(c), a))]
    facts += [
        bor(a, b)
        for p, q in itertools.combinations(flags, 2)
        for a in (p, bnot(p))
        for b in (q, bnot(q))
    ]
    return preserved(m, [f for f in dict.fromkeys(facts) if replace(f, m.start) is TRUE])


def preserved(m, facts):
    """The largest part of `facts` that every update preserves."""
    while facts:
        memo, solver = {}, z3.Solver()
        solver.set("timeout", 500)
        solver.add(*(to_z3(f, memo) for f in facts))
        kept = []
        for f in facts:
            solver.push()
            solver.add(z3.Not(to_z3(replace(f, m.step), memo)))
            if solver.check() == z3.unsat:
                kept.append(f)
            solver.pop()
        if kept == facts:
            break
        facts = kept
    return facts


def search(fold):
    """The smallest summary any way of joining shapes finds, and its model."""
    m = model(fold)
    best, reasons = None, []
    for order, fixed, from_identity in itertools.product([False, True], repeat=3):
        try:
            found = attempt(m.step, m.state, Shapes(order, fixed), from_identity)
        except Decline as e:
            reasons.append(str(e))
            continue
        found.size = len(found.names) + (not found.empty)
        if best is None or found.size < best.size:
            best = found
    if best is None:
        raise Decline(max(set(reasons), key=reasons.count))
    return m, best

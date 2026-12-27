"""wide1.py [-v] DUMP...: how much of a program needs a wide version (bn-ox7c5, 2026-12-27).

Interval analysis with branch facts as in bigint/ranges.py, now for each function, with
data flow through calls and collections. Only checks that fail at the limit of an Int count.
  twin A   everything that can run after an unproven check, and after a call that can come back wide
  twin B   only blocks in which a value that can be wide is live or used (the rest could be the fast code again)
Lengths are at most 2^47. i64 results of the runtime are unknown.
"""
import re, sys, json
from collections import Counter, defaultdict
sys.setrecursionlimit(10**6)
MIN, MAX = -(2**63), 2**63 - 1
LEN, FULL = 2**47, (MIN, MAX)
STEPS = sorted({0, 1, -1, 2**8, 2**16, 2**21, 2**31, 2**32, LEN, 2**48, 2**56, 2**60, 2**62, MAX, -(2**8), -(2**31), -LEN, -(2**56), -(2**62), MIN})
VAL = re.compile(r"%\d+")
TARGET = re.compile(r"(bb\d+)\(([^)]*)\)")
WORDS = "this Int needs more than 64 bits"

class Fn: pass

def parse(path):
    fns, sites, names, fn, block = {}, set(), {}, None, None
    for raw in open(path):
        line = raw.rstrip("\n")
        if fn is None:
            m = re.match(r"site(\d+) ", line)
            if m and WORDS in line:
                sites.add(m[1])
            m = re.match(r'(fn\d+) "([^"]*)"\((.*?)\) -> \((.*?)\)(.*)$', line)
            if m:
                names[m[1]] = m[2]
                if not line.endswith("{"):
                    continue
                fn = Fn()
                fn.id, fn.name, fn.blocks, fn.order, fn.type = m[1], m[2], {}, [], {}
                fn.results = [t.strip() for t in m[4].split(",") if t.strip()]
                fns[fn.id] = fn
            continue
        if line == "}":
            fn = None
            continue
        m = re.match(r"^(bb\d+)\((.*?)\):", line)
        if m:
            block = Fn()
            block.params, block.ops, block.term = [], [], None
            for name, ty in re.findall(r"(%\d+): ([^,]+(?:<[^>]*>)?)", m[2]):
                block.params.append(name)
                fn.type[name] = ty
            fn.blocks[m[1]] = block
            fn.order.append(m[1])
            continue
        body = re.split(r" @origin| reason=", line.strip())[0]
        if " = " in body and body.startswith("%"):
            left, right = body.split(" = ", 1)
            results = []
            for name, ty in re.findall(r"(%\d+): ([^,]+)", left):
                results.append(name)
                fn.type[name] = ty
            op, _, rest = right.partition(" ")
            block.ops.append((op, results, VAL.findall(rest), rest))
        else:
            op, _, rest = body.partition(" ")
            if op == "call":
                block.ops.append((op, [], VAL.findall(rest), rest))
            elif op == "try.call":
                callee = re.match(r"(fn\d+)\(([^)]*)\)", rest)
                after = rest[callee.end():]
                targets = re.findall(r"bb\d+", after)
                block.term = (op, [(targets[0], None)], VAL.findall(rest), rest)
                block.call = (callee[1], VAL.findall(callee[2]))
            else:
                edges = [(t, VAL.findall(a)) for t, a in TARGET.findall(rest)]
                if op == "unwind":
                    edges = []
                block.term = (op, edges, VAL.findall(rest), rest)
    return fns, sites, names

import os
# With FACTS=1: results of functions that give an index, a length or a count, by name. With FACTS=2: of all (an upper bound that is not true).
NAMES = {}
INDEX = re.compile(r"find|seek|len|count|offset|place|index|order|group|runes|split|word_count|json_look|json_token|grapheme|bytes_get|bytes_rune|bytes_find|is_")
def EXT(rest):
    mode = os.environ.get("FACTS")
    name = NAMES.get(re.match(r"(fn\d+)?", rest)[0] or "", "")
    return (-1, LEN) if mode == "2" and name.startswith("nc_") or mode == "1" and INDEX.search(name) else FULL

def intervals(fn):
    blocks, preds = fn.blocks, defaultdict(list)
    for name in fn.order:
        for i, (t, args) in enumerate(blocks[name].term[1]):
            preds[t].append((name, i, args))
    entry, order, seen = fn.order[0], [], {fn.order[0]}
    stack = [(entry, iter([t for t, _ in blocks[entry].term[1]]))]
    while stack:
        name, it = stack[-1]
        nxt = next((t for t in it if t not in seen), None)
        if nxt is None:
            order.append(name); stack.pop()
        else:
            seen.add(nxt); stack.append((nxt, iter([t for t, _ in blocks[nxt].term[1]])))
    order.reverse()
    rank, idom, changed = {b: i for i, b in enumerate(order)}, {entry: entry}, True
    while changed:
        changed = False
        for b in order[1:]:
            new = None
            for p, _, _ in preds[b]:
                if p in idom and p in rank:
                    if new is None: new = p
                    else:
                        a = p
                        while a != new:
                            while rank[a] > rank[new]: a = idom[a]
                            while rank[new] > rank[a]: new = idom[new]
            if idom.get(b) != new: idom[b] = new; changed = True
    define = {r: op for b in order for op in blocks[b].ops for r in op[1]}
    rng, checked, refine, count = {}, {}, {}, Counter()
    meet = lambda a, b: (max(a[0], b[0]), min(a[1], b[1]))
    def at(v, b):
        out = rng.get(v)
        if out is None: return None
        while True:
            r = refine.get(b)
            if r and v in r: out = meet(out, r[v])
            if idom[b] == b: return out if out[0] <= out[1] else (out[0], out[0])
            b = idom[b]
    def facts(pred, edge):
        term, out = blocks[pred].term, {}
        if term[0] != "branch": return out
        d = define.get(term[2][0])
        if not d or not d[0].startswith("cmp."): return out
        x, y = d[2][:2]
        if fn.type.get(x) != "i64": return out
        a, c = at(x, pred), at(y, pred)
        if a is None or c is None: return out
        op = d[0][4:]
        if edge == 1: op = {"lt": "ge", "ge": "lt", "gt": "le", "le": "gt", "eq": "ne", "ne": "eq"}[op]
        if op == "lt": out[x], out[y] = (MIN, c[1] - 1), (a[0] + 1, MAX)
        elif op == "le": out[x], out[y] = (MIN, c[1]), (a[0], MAX)
        elif op == "gt": out[x], out[y] = (c[0] + 1, MAX), (MIN, a[1] - 1)
        elif op == "ge": out[x], out[y] = (c[0], MAX), (MIN, a[1])
        elif op == "eq": out[x] = out[y] = meet(a, c)
        return out
    def assign(v, new):
        old = rng.get(v)
        if old is not None:
            new = (min(old[0], new[0]), max(old[1], new[1]))
            if new == old: return False
            count[v] += 1
            if count[v] > 6:
                new = (new[0] if new[0] == old[0] else max(s for s in STEPS if s <= new[0]), new[1] if new[1] == old[1] else min(s for s in STEPS if s >= new[1]))
        rng[v] = new
        return True
    for p in blocks[entry].params: rng[p] = FULL
    for _ in range(400):
        changed = False
        for b in order:
            block, ps = blocks[b], [p for p in preds[b] if p[0] in rank]
            if len(ps) == 1:
                f = facts(ps[0][0], ps[0][1])
                if f != refine.get(b, {}): refine[b] = f; changed = True
            for i, param in enumerate(block.params):
                if fn.type[param] != "i64" or b == entry: continue
                for p, edge, args in ps:
                    if args is None or i >= len(args):
                        changed |= assign(param, FULL); continue
                    got = at(args[i], p)
                    if got is None: continue
                    f = facts(p, edge)
                    if args[i] in f: got = meet(got, f[args[i]])
                    if got[0] <= got[1]: changed |= assign(param, got)
            for op, results, args, rest in block.ops:
                if not results or fn.type[results[0]] != "i64":
                    if op == "call":
                        for r in results:
                            if fn.type[r] == "i64": changed |= assign(r, EXT(rest))
                    continue
                r, kind = results[0], op.split(".")[-1]
                if op == "const":
                    n = int(re.search(r"-?\d+", rest)[0]); changed |= assign(r, (n, n))
                elif op == "padding": changed |= assign(r, (0, 0))
                elif op == "len": changed |= assign(r, (0, LEN))
                elif op == "select":
                    for v in args[1:]:
                        got = at(v, b)
                        if got: changed |= assign(r, got)
                elif kind in ("add", "sub", "mul"):
                    x, y = at(args[0], b), at(args[1], b)
                    if x is None or y is None: continue
                    if kind == "add": out = (x[0] + y[0], x[1] + y[1])
                    elif kind == "sub": out = (x[0] - y[1], x[1] - y[0])
                    else:
                        c = [p * q for p in x for q in y]; out = (min(c), max(c))
                    fits = MIN <= out[0] and out[1] <= MAX
                    if op.startswith("checked"): checked[r] = (b, op, fits, x, y, results[1])
                    elif not fits: out = FULL
                    changed |= assign(r, (max(out[0], MIN), min(out[1], MAX)))
                elif op == "checked.div":
                    x, y = at(args[0], b), at(args[1], b)
                    if x is None or y is None: continue
                    checked[r] = (b, op, not (x[0] == MIN and y[0] <= -1 <= y[1]), x, y, results[1])
                    big = max(abs(x[0]), abs(x[1]))
                    changed |= assign(r, (max(-big, MIN) if x[0] < 0 or y[0] < 0 else 0, min(big, MAX)))
                else:
                    for v in results:
                        if fn.type[v] == "i64": changed |= assign(v, EXT(rest) if op == "call" else FULL)
        if not changed: break
    fn.preds, fn.reach, fn.checked = preds, order, checked
    live, changed = {b: set() for b in order}, True
    while changed:
        changed = False
        for b in reversed(order):
            block, now = blocks[b], set()
            for t, _ in block.term[1]: now |= live[t] - set(blocks[t].params)
            now |= set(block.term[2])
            for op, results, args, _ in reversed(block.ops):
                now -= set(results); now |= set(args)
            now -= set(block.params)
            if now != live[b]: live[b] = now; changed = True
    fn.live = live
    fn.size = {b: len(blocks[b].ops) + 1 for b in order}

def counter(c):
    return c[1] == "checked.add" and any(p[0] >= 0 and q[0] >= 0 and q[1] <= 256 for p, q in ((c[3], c[4]), (c[4], c[3])))

def program(path, verbose=False):
    fns, sites, names = parse(path)
    NAMES.clear(); NAMES.update(names)
    for fn in fns.values(): intervals(fn)
    # Which checks end at the limit of an Int: the flag's branch leads to a failure at such a site.
    for fn in fns.values():
        flags = {}
        for b in fn.reach:
            t = fn.blocks[b].term
            if t[0] == "branch":
                bad = fn.blocks[t[1][0][0]]
                m = re.search(r"site(\d+)", bad.term[3]) if bad.term[0] in ("unwind", "fail") else None
                flags[t[2][0]] = bool(m and m[1] in sites)
                if flags[t[2][0]]: fn.blocks[b].ok = t[1][1][0]
        fn.ints = {r: c for r, c in fn.checked.items() if flags.get(c[5])}
        fn.risky = {r: c for r, c in fn.ints.items() if not c[2] and not counter(c)}
    uses = {}
    for fn in fns.values():
        u = defaultdict(list)
        for b in fn.reach:
            block = fn.blocks[b]
            for op in block.ops:
                for a in op[2]: u[a].append(("op", op, b))
            t = block.term
            if t[0] == "try.call":
                for i, a in enumerate(block.call[1]): u[a].append(("param", (block.call[0], i), b))
            elif t[0] == "return":
                for i, a in enumerate(t[2]): u[a].append(("return", i, b))
            else:
                for target, args in t[1]:
                    for i, a in enumerate(args or []):
                        if i < len(fn.blocks[target].params): u[a].append(("value", fn.blocks[target].params[i], target))
                if t[0] == "branch": u[t[2][0]].append(("test", None, b))
        uses[fn.id] = u
    callers = defaultdict(list)
    for fn in fns.values():
        for b in fn.reach:
            block = fn.blocks[b]
            if block.term[0] == "try.call": callers[block.call[0]].append((fn, block.term[1][0][0]))
            for op in block.ops:
                if op[0] == "call":
                    m = re.match(r"(fn\d+)", op[3])
                    if m and m[1] in fns: callers[m[1]].append((fn, op[1]))
    wide = {f: set() for f in fns}
    todo = [(fn.id, r) for fn in fns.values() for r in fn.risky]
    entered, extern, wide_results = set(), Counter(), defaultdict(set)
    can = lambda fn, v: fn.type.get(v) in ("i64", "buffer<rows>", "buffer<i64>")
    while todo:
        f, v = todo.pop()
        fn = fns[f]
        if v in wide[f] or not can(fn, v): continue
        wide[f].add(v)
        for kind, what, b in uses[f][v]:
            if kind == "value": todo.append((f, what))
            elif kind == "param":
                callee = fns.get(what[0])
                if callee:
                    entered.add(what[0]); todo.append((what[0], callee.blocks[callee.order[0]].params[what[1]]))
            elif kind == "return":
                wide_results[f].add(what)
                for caller, where in callers[f]:
                    r = where if isinstance(where, list) else caller.blocks[where].params
                    if what < len(r): todo.append((caller.id, r[what]))
            elif kind == "op":
                op, results, args, rest = what
                last = op.split(".")[-1]
                if op == "select" or last in ("add", "sub", "mul", "div"): todo += [(f, r) for r in results[:1]]
                elif op == "load": todo += [(f, r) for r in results[:1]]
                elif op == "store": todo.append((f, args[0]))
                elif op == "call":
                    m = re.match(r"(fn\d+)", rest)
                    if m[1] in fns:
                        params = fns[m[1]].blocks[fns[m[1]].order[0]].params
                        entered.add(m[1]); todo += [(m[1], params[i]) for i, a in enumerate(args) if a == v]
                    else:
                        extern[names[m[1]]] += 1
                        word = fn.type[v] == "i64"
                        name = names[m[1]]
                        # A word that is put into a collection makes that wide; what is read from a wide one can be wide.
                        if word and not re.search(r"format|text_v1|show|find|get|child_v1|span_v1|slice|alloc|make", name): todo += [(f, a) for a in args if fn.type[a] in ("buffer<rows>", "buffer<i64>")]
                        if word and re.search(r"find|get|child_v1|span_v1|slice|alloc|make|_text_v1|_word_v1$", name) and "set" not in name: continue
                        todo += [(f, r) for r in results if can(fn, r)]
    if os.environ.get("WIDE_OUT"):
        with open(os.environ["WIDE_OUT"] + "/" + path.split("/")[-1][:-4] + ".set", "w") as f:
            for name, fn in fns.items():
                for v in sorted(wide[name]):
                    if fn.type.get(v) == "i64": f.write(f"w {name[2:]} {v[1:]}\n")
                for v in fn.risky: f.write(f"r {name[2:]} {v[1:]}\n")
    total = sum(sum(fn.size.values()) for fn in fns.values())
    out = {"functions": len(fns), "instructions": total, "checked": sum(len(f.checked) for f in fns.values()), "int_checks": sum(len(f.ints) for f in fns.values()), "unproven": sum(len(f.risky) for f in fns.values())}
    returns = {f for f in fns if wide_results[f]}
    A = B = 0
    twins, ints, owners, wides = 0, [], [], []
    for f, fn in fns.items():
        starts = [fn.blocks[c[0]].ok for c in fn.risky.values()]
        if f in entered: starts.append(fn.order[0])
        for b in fn.reach:
            block = fn.blocks[b]
            if block.term[0] == "try.call" and block.call[0] in returns: starts.append(block.term[1][0][0])
        seen, stack = set(), list(starts)
        while stack:
            b = stack.pop()
            if b in seen: continue
            seen.add(b); stack += [t for t, _ in fn.blocks[b].term[1]]
        a = sum(fn.size[b] for b in seen if b in fn.size)
        A += a
        twins += a > 0
        touched = {b for b in fn.reach if fn.live[b] & wide[f] or set(fn.blocks[b].params) & wide[f] or any(set(op[1] + op[2]) & wide[f] for op in fn.blocks[b].ops) or set(fn.blocks[b].term[2]) & wide[f]}
        bb = sum(fn.size[b] for b in touched & seen)
        B += bb
        for r, c in fn.risky.items():
            l = fn.live[fn.blocks[c[0]].ok] | {r}
            ints.append(sum(fn.type[v] == "i64" for v in l)); owners.append(sum(fn.type[v].startswith("buffer") for v in l)); wides.append(len(l & wide[f]))
        if verbose and (a or fn.ints):
            print(f"   {fn.name[:26]:26} {sum(fn.size.values()):6} instructions, {len(fn.ints):3} Int checks, {len(fn.risky):3} unproven, after them {a:6}, with a wide value {bb:6}")
    mid = lambda xs: sorted(xs)[len(xs) // 2] if xs else 0
    out |= {"twins": twins, "A": A, "B": B, "A%": round(100 * A / total, 1), "B%": round(100 * B / total, 1), "live i64": mid(ints), "live owners": mid(owners), "live wide": mid(wides), "extern": dict(extern.most_common(40)), "values": sum(len(w) for w in wide.values()), "all values": sum(len(fn.type) for fn in fns.values())}
    return out

if __name__ == "__main__":
    args = [a for a in sys.argv[1:] if a != "-v"]
    rows = {}
    for path in args:
        name = path.split("/")[-1][:-4]
        r = rows[name] = program(path, "-v" in sys.argv)
        print(f"{name:20} fns {r['functions']:3} ins {r['instructions']:6} Int checks {r['int_checks']:4} unproven {r['unproven']:4} | twins {r['twins']:3} A {r['A%']:5}% B {r['B%']:5}% | live i64 {r['live i64']:3} owners {r['live owners']:3} wide {r['live wide']:2}", flush=True)
    json.dump(rows, open(f"/home/bob/src/tessera/target/review/wide-native/wide1-{os.environ.get('FACTS', '0')}.json", "w"), indent=1)

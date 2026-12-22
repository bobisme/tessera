"""Run the search on exported Tessera programs and check every answer.

Usage: trial.py GRAPHS.jsonl RESULTS_DIR [--no-lean]
"""

import json
import random
import re
import subprocess
import sys
import time
from pathlib import Path

import lean
from search import (
    FALSE, TRUE, Decline, add, atom, band, bnot, bor, bvar, constant, eq, evaluate,
    ite, ivar, le, mul, num, quot, replace, scale, search, sub, tree_expr, variables,
)

TESSERA = "/tmp/opencode/bin/tessera"


class Fold:
    """state: name -> kind. start, step, answer: expressions."""


def join(c, a, b):
    if isinstance(a, dict):
        return {k: join(c, a[k], b[k]) for k in a}
    return ite(c, a, b)


def flatten(v, prefix="s"):
    if isinstance(v, dict):
        return {k2: e for k, w in v.items() for k2, e in flatten(w, f"{prefix}.{k}").items()}
    return {prefix: v}


def unflatten(like, get, prefix="s"):
    if isinstance(like, dict):
        return {k: unflatten(w, get, f"{prefix}.{k}") for k, w in like.items()}
    return get(prefix)


def read_graph(graph):
    """Turn a typed graph into one fold over the only argument."""
    if "error" in graph:
        raise Decline("does not compile as an entry: " + graph["error"].splitlines()[0][:80])
    steps, kinds = graph["steps"], graph["kinds"]
    if len(graph["inputs"]) != 1 or not graph["inputs"][0].startswith("Seq "):
        raise Decline("input is not one sequence")
    if graph["inputs"][0] != "Seq Int":
        raise Decline(f"elements are {graph['inputs'][0][4:]}")
    if len(graph["outputs"]) != 1:
        raise Decline("several outputs")
    slots, folds = {0: "xs"}, []

    def value(i):
        v = slots[i]
        if isinstance(v, str):
            raise Decline("uses the whole sequence outside the fold")
        return v

    def leaves(layout):
        if isinstance(layout, int):
            return value(layout)
        if "record" in layout:
            return {name: leaves(v) for name, v in layout["record"]}
        return {str(i): leaves(v) for i, v in enumerate(layout["tuple"])}

    def run(start, end):
        i = start
        while i < end:
            s, slot = steps[i], i + 1
            op = s["op"]
            if op == "input" and slot in slots:
                pass
            elif op == "input":
                slots[slot] = None
            elif op == "argument":
                slots[slot] = "xs"
            elif op == "int":
                slots[slot] = num(s["value"])
            elif op == "bool":
                slots[slot] = TRUE if s["value"] else FALSE
            elif op == "copy":
                slots[slot] = slots[s["src"]]
            elif op == "boundary":
                slots[slot] = slots[s["body"][2]]
            elif op == "product":
                slots[slot] = leaves(s["layout"])
            elif op == "field":
                slots[slot] = value(s["src"])[s["name"]]
            elif op == "update":
                slots[slot] = {**value(s["src"]), **{n: value(v) for n, v in s["fields"]}}
            elif op == "unary" and s["name"] in ("Neg", "Not", "ToInt"):
                v = value(s["src"])
                slots[slot] = {"Neg": lambda: scale(v, -1), "Not": lambda: bnot(v), "ToInt": lambda: v}[s["name"]]()
            elif op == "binary":
                slots[slot] = binary(s["name"], value(s["src"]), value(s["rhs"]))
            elif op == "select":
                a, b = (value(arm[2]) for arm in s["arms"])
                slots[slot] = join(value(s["src"]), a, b)
            elif op == "logical":
                f = band if s["and"] else bor
                slots[slot] = f(value(s["src"]), value(s["rhs"][2]))
            elif op == "repeat" and s["kind"] == "Fold":
                if slots[s["src"]] != "xs" or folds:
                    raise Decline("not a single fold over the input")
                seed = value(s["seed"])
                fold = Fold()
                flat = flatten(seed)
                fold.state = {n: "Int" if e.kind == "lin" else "Bool" for n, e in flat.items()}
                fold.start = flat
                if any(variables(e) for e in flat.values()):
                    raise Decline("the starting state is not fixed")
                var = lambda n: ivar(n) if fold.state[n] == "Int" else bvar(n)
                # The body was visited before this step with unknown inputs.
                slots[s["state"]] = unflatten(seed, var)
                slots[s["item"]] = ivar("x")
                folds.append(fold)
                a, b, result = s["body"]
                run(a, b)
                fold.step = flatten(value(result))
                slots[slot] = unflatten(seed, var)
            else:
                name = s.get("name") or s.get("kind") or op
                raise Decline(f"uses {name}")
            i += 1

    # Visit folds before their bodies: a body needs its inputs bound first.
    bodies = [tuple(s["body"][:2]) for s in steps if s["op"] == "repeat"]
    i = 0
    while i < len(steps):
        inside = [b for b in bodies if b[0] <= i < b[1]]
        if inside:
            i = max(b[1] for b in inside)
            continue
        run(i, i + 1)
        i += 1
    if not folds:
        raise Decline("no fold")
    fold = folds[0]
    fold.answer = value(graph["outputs"][0][1])
    if isinstance(fold.answer, dict):
        raise Decline("the answer is not one number")
    live = variables(fold.answer) & fold.state.keys()
    while True:
        more = {v for n in live for v in variables(fold.step[n]) if v in fold.state} | live
        if more == live:
            break
        live = more
    for part in ("state", "start", "step"):
        setattr(fold, part, {n: v for n, v in getattr(fold, part).items() if n in live})
    return fold


def binary(name, a, b):
    if a.kind != "lin" or b.kind != "lin":
        if name not in ("Equal", "Unequal"):
            raise Decline(f"{name} of values that are not integers")
        same = bor(band(a, b), band(bnot(a), bnot(b)))
        return same if name == "Equal" else bnot(same)
    ops = {
        "Add": lambda: add(a, b), "Sub": lambda: sub(a, b), "Mul": lambda: mul(a, b),
        "Quotient": lambda: quot(a, b),
        "Equal": lambda: eq(a, b), "Unequal": lambda: bnot(eq(a, b)),
        "Less": lambda: bnot(le(b, a)), "LessEqual": lambda: le(a, b),
        "Greater": lambda: bnot(le(a, b)), "GreaterEqual": lambda: le(b, a),
    }
    if name not in ops:
        raise Decline(f"uses {name}")
    return ops[name]()


def summarise(found, xs):
    """None is the separate marker for an empty chunk."""
    p = None
    if found.empty:
        p = {k: evaluate(e, {}) for k, e in found.first.items()}
    for x in xs:
        if p is None:
            p = {k: evaluate(e, {"x": x}) for k, e in found.first.items()}
        else:
            memo = {}
            env = {**p, "x": x}
            p = {k: evaluate(e, env, memo) for k, e in found.push.items()}
    return p


def merge(found, a, b):
    if a is None or b is None:
        return b if a is None else a
    env = {f"l.{k}": v for k, v in a.items()} | {f"r.{k}": v for k, v in b.items()}
    memo = {}
    return {k: evaluate(e, env, memo) for k, e in found.merge.items()}


def answer(fold, found, effect, p):
    state = {n: evaluate(e, {}) for n, e in fold.start.items()}
    if p is not None:
        env = {**state, **p}
        state = {n: evaluate(e, env) for n, e in effect.items()}
    return evaluate(fold.answer, state)


def samples(rng, count, most):
    out = [([], []), ([], [3]), ([-2], []), ([5], [5])]
    while len(out) < count:
        reach = rng.choice([r for r in (1, 2, 5, 30) if r <= most])
        draw = lambda n: [rng.randint(-reach, reach) for _ in range(n)]
        out.append((draw(rng.choice([0, 1, 2, 3, 6, 9])), draw(rng.choice([0, 1, 2, 3, 6, 9]))))
    return out


def original(file, entry, inputs):
    """Run the real program once over all inputs, through a wrapper module."""
    source = Path(file).read_text()
    if entry != "main":
        raise Decline("only main entries can be checked")
    body, count = re.subn(r"^(pub )?main\(", "originalCase(", source, flags=re.M)
    assert count == 1
    body += "\nmain(all) : Seq (Seq Int) → Seq Int ← map(one ↦ originalCase(one), all)\n"
    done = subprocess.run(
        [TESSERA, "run", write_temp(body), "-"],
        input=json.dumps([inputs]), capture_output=True, text=True, timeout=300,
    )
    if done.returncode:
        raise RuntimeError(done.stderr[:300] or done.stdout[:300])
    text = done.stdout.strip()
    return json.loads(text[text.index("[") : text.rindex("]") + 1])


def write_temp(body):
    path = Path("/tmp/opencode/merge-case.tes")
    path.write_text(body)
    return str(path)


def numbers(v):
    if isinstance(v, dict):
        (v,) = v.values()
    return v


def main():
    graphs, out = Path(sys.argv[1]), Path(sys.argv[2])
    out.mkdir(parents=True, exist_ok=True)
    rows = ["case\tentry\toutcome\tkept\tsearch_ms\tsplits\tlean_s\tdetail"]
    for line in graphs.read_text().splitlines():
        item = json.loads(line)
        if "--main" in sys.argv and item["entry"] != "main":
            continue
        name, entry = Path(item["file"]).stem, item["entry"]
        begin = time.perf_counter()
        try:
            fold = read_graph(item["graph"])
            m, found = search(fold)
        except Decline as e:
            ms = (time.perf_counter() - begin) * 1000
            rows.append(f"{name}\t{entry}\tdeclined\t-\t{ms:.0f}\t-\t-\t{e}")
            print(rows[-1], flush=True)
            continue
        except Exception as e:  # A crash is a failure of the search.
            ms = (time.perf_counter() - begin) * 1000
            rows.append(f"{name}\t{entry}\tcrashed\t-\t{ms:.0f}\t-\t-\t{type(e).__name__}: {e}")
            print(rows[-1][:300], flush=True)
            continue
        ms = (time.perf_counter() - begin) * 1000
        effect = {n: tree_expr(t, m.state) for n, t in found.effect.items()}
        for reach in (30, 5, 2):  # Smaller numbers if the source overflows.
            pairs = samples(random.Random(1), 2000, reach)
            try:
                want = numbers(original(item["file"], entry, [a + b for a, b in pairs]))
                break
            except RuntimeError as e:
                print(f"{name}: source failed with values up to {reach}: {e}", flush=True)
        else:
            raise SystemExit(f"{name}: cannot run the source")
        wrong = None
        for (a, b), w in zip(pairs, want, strict=True):
            got = answer(m, found, effect, merge(found, summarise(found, a), summarise(found, b)))
            if got != w:
                wrong = f"{a} ++ {b}: expected {w}, got {got}"
                break
        text = lean.module(name, fold, m, found, effect)
        path = out / f"{name}.lean"
        path.write_text(text)
        proof, seconds = "skipped", 0.0
        if "--no-lean" not in sys.argv:
            begin = time.perf_counter()
            done = subprocess.run(["timeout", "120", "lean", "-DwarningAsError=true", str(path)], capture_output=True, text=True)
            seconds = time.perf_counter() - begin
            proof = "proved" if done.returncode == 0 else "unproved"
            if done.returncode:
                (out / f"{name}.log").write_text(done.stdout + done.stderr)
        outcome = "WRONG" if wrong else {"proved": "found", "unproved": "unproved", "skipped": "tested"}[proof]
        kept = ", ".join(f"{k} := {e}" for k, e in found.push.items())
        rows.append(f"{name}\t{entry}\t{outcome}\t{found.size}\t{ms:.0f}\t{0 if wrong else len(pairs)}\t{seconds:.1f}\t{wrong or kept}")
        print(rows[-1][:400], flush=True)
    (out / "results.tsv").write_text("\n".join(rows) + "\n")


if __name__ == "__main__":
    main()

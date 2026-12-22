# Written by the independent reviewer.
# Score every surviving candidate rule, not only the chosen ten.
import sys, re, json
import score, suggest
from concurrent.futures import ThreadPoolExecutor
H = score.HERE
pool = ThreadPoolExecutor(24)
tot = 0
chosen = json.load(open(H / 'results.json'))
for n in score.MODULES:
    o = (H / f"modules/{n}.tes").read_text()
    m = suggest.Module(n, o)
    own = [(f, a, r) for f, (a, r) in m.functions.items()]
    names = {}
    for ty in sorted({t for _, a, _ in own for t in a}):
        if m.drawable(ty):
            stem = {"Int": "n", "Real": "x", "String": "s", "Bool": "flag", "Rune": "rune"}.get(ty, "")
            for c in range(2):
                names[f"{stem or 'v' + str(len(names) - c)}{'ab'[c]}"] = ty
    helpers, _ = score.split_rules((H / f"suggested/{n}.tes").read_text())
    rules, txt = {}, {}
    for i, l in enumerate((H / f"suggested/{n}.all").read_text().splitlines()):
        l = l.strip()
        if not l:
            continue
        body, cond = l.split(' ', 1)[1].strip(), None
        if '   if ' in body:
            body, cond = body.rsplit('   if ', 1)
        bare = re.sub(r'"(?:[^"\\]|\\.)*"', '', body + ' ' + (cond or ''))
        used = [v for v in names if re.search(rf"(?<!\.)\b{v}\b", bare)]
        g = ", ".join(f"{v}: {names[v]}" for v in used) or "unused: Int"
        k = f"c{i}"
        txt[k] = l
        rules[k] = f'property "{k}"\n  for {g}\n' + (f"    requires {cond}\n" if cond else "") + f"    assert {body}\n"
    runs = list(pool.map(lambda s: score.status(o, helpers, rules, s), [0, 1, 2]))
    if any(r is None for r in runs):
        print(n, "NOLOAD", len(rules))
        continue
    good = {k: v for k, v in rules.items() if all(r.get(k) == "passed" for r in runs)}
    jobs = [(i, s) for i in range(1, 9) for s in (0, 1, 2)]
    c = {i: set() for i in range(1, 9)}
    found = pool.map(lambda j: score.status((H / f"bugs/{n}-{j[0]}.tes").read_text(), helpers, good, j[1]), jobs)
    for j, r in zip(jobs, found):
        if r is None:
            print("noload", n, j)
            continue
        c[j[0]] |= {k for k, v in r.items() if v == "failed"}
    k = sum(map(bool, c.values()))
    tot += k
    print(n, "candidates", len(rules), "pass", len(good), "bugs caught by any", k)
    for i, v in c.items():
        print("   ", i, len(v), "chosen caught" if chosen[f"{n}-{i}"]["suggested"] else "chosen missed",
              [txt[x] for x in sorted(v, key=lambda x: len(txt[x]))[:2]])
    mu = suggest.mutants(m)
    probe = {"x": 'property "x"\n  for q: Int\n    assert q = q\n'}
    print("    mutants", len(mu), "load", sum(bool(r) for r in pool.map(lambda t: score.status(t, "", probe, 0), mu)))
print("total", tot)

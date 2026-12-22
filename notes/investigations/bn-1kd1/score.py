"""bn-1kd1: do written tests catch a bug put back (guard), or record its wrong answer (expose)?

usage: score.py OUT.json SET=DIR...   where DIR/<id>/{fixed,buggy}.tes share the same tests at the end
Control: the same number (and five times as many) recorded answers to random inputs of random functions.
"""
import json, os, re, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor

T = "/tmp/opencode/bin/tessera"
C = "/tmp/opencode/bin/tessera-control"
SEEDS = 20
os.makedirs("/dev/shm/bn-1kd1", exist_ok=True)


def tessera(source, *args, binary=T, env=None, timeout=300):
    with tempfile.TemporaryDirectory(dir="/dev/shm/bn-1kd1") as d:
        p = d + "/m.tes"
        open(p, "w").write(source)
        try:
            r = subprocess.run([binary, "test", *args, p], capture_output=True, text=True, timeout=timeout,
                               env={**os.environ, **(env or {})}, cwd=d)
        except subprocess.TimeoutExpired:
            return None, "", "timeout"
        return open(p).read(), r.stdout, r.stderr


def failing(source, timeout=60):
    """Names of failing cases, or None if the file did not run or did not stop."""
    _, out, err = tessera(source, "--json", timeout=timeout)
    try:
        report = json.loads(out)
    except ValueError:
        return None, err or out[:300]
    names = {}
    for c in report["cases"]:
        names[json.dumps(c["id"]["declaration"])] = c["status"]
    return {n for n, s in names.items() if s.lower() != "passed"}, len(names)


def catches(source, tests):
    """Which of these test blocks fail on this source. A run that does not stop counts as failing.
    None: the test does not compile here, because the fix renamed or retyped a function. No evidence."""
    if not tests:
        return []
    found = outcomes(source + "".join(tests), 60)
    if isinstance(found, dict):
        return [found[name(t)] for t in tests]
    out = []
    for t in tests:
        found = outcomes(source + t, 10)
        out.append(found[name(t)] if isinstance(found, dict) else True if found == "timeout" else None)
    return out


def outcomes(source, timeout):
    _, out, err = tessera(source, "--json", timeout=timeout)
    try:
        cases = json.loads(out)["cases"]
    except ValueError:
        return err
    return {c["id"]["declaration"].get("name"): False if c["status"] == "passed" else True if c.get("failure") else None
            for c in cases}


name = lambda t: re.search(r'^test "([^"]+)"', t, re.M).group(1)


def written(source):
    new, out, err = tessera(source, "--mutate", "--write")
    if new is None:
        return None, err
    assert new.startswith(source.rstrip("\n")), "source changed"
    tail = new[len(source):]
    blocks = [b for b in re.split(r"(?=\n# Unreviewed:)", tail) if b.strip()]
    line = [l for l in out.split("\n") if l.startswith("mutation:")]
    return blocks, (line or [err[:300]])[-1]


def random_tests(source, seed, count):
    _, out, err = tessera(source, "--mutate", binary=C, env={"TESSERA_CONTROL": f"{seed},{count}"})
    tests = [f'\ntest "random {i}"\n  {a}\n' for i, (_, a) in enumerate(json.loads(out))]
    return [t for t, bad in zip(tests, catches(source, tests)) if bad is False]


def direction(source, other):
    tests, note = written(source)
    if tests is None:
        return {"note": note, "tests": 0, "caught": False, "control": 0.0, "control5": 0.0}
    hits = catches(other, tests)
    n = len(tests)
    same = more = 0
    if n:
        for seed in range(1, SEEDS + 1):
            pool = random_tests(source, seed, 5 * n + 10)[: 5 * n]
            result = catches(other, pool)
            same += any(h is True for h in result[:n])
            more += any(h is True for h in result)
    return {"note": note, "tests": n, "caught": any(h is True for h in hits), "control": same / SEEDS, "control5": more / SEEDS,
            "catching": [t.strip() for t, h in zip(tests, hits) if h], "uncompilable": hits.count(None)}


def one(job):
    group, id, fixed, buggy = job
    f, b = open(fixed).read(), open(buggy).read()
    f, b = f.rstrip("\n") + "\n", b.rstrip("\n") + "\n"
    ff, nf = failing(f)
    fb, nb = failing(b)
    row = {"set": group, "id": id, "cases": nf}
    if ff is None or ff or not nf:
        return {**row, "drop": f"fixed code does not pass its tests: {nf if ff is None else sorted(ff)}"}
    if fb is None and nb != "timeout":
        return {**row, "drop": f"buggy code does not run: {nb}"}
    if fb is None or fb:
        return {**row, "drop": "existing tests already catch it"}
    return {**row, "guard": direction(f, b), "expose": direction(b, f)}


jobs = []
for arg in sys.argv[2:]:
    group, d = arg.split("=")
    for id in sorted(os.listdir(d)):
        if os.path.exists(f"{d}/{id}/fixed.tes"):
            jobs.append((group, id, f"{d}/{id}/fixed.tes", f"{d}/{id}/buggy.tes"))
with ThreadPoolExecutor(8) as pool:
    rows = list(pool.map(one, jobs))
json.dump(rows, open(sys.argv[1], "w"), indent=1, ensure_ascii=False)
for group in dict.fromkeys(r["set"] for r in rows):
    mine = [r for r in rows if r["set"] == group]
    kept = [r for r in mine if "drop" not in r]
    print(f"\n{group}: {len(mine)} bugs, {len(kept)} missed by their existing tests")
    for r in mine:
        if "drop" in r:
            print(f"  {r['id']:18} dropped: {str(r['drop'])[:150]}")
        else:
            g, e = r["guard"], r["expose"]
            print(f"  {r['id']:18} guard {'YES' if g['caught'] else 'no ':3} ({g['tests']} tests; random {g['control']:.2f}, x5 {g['control5']:.2f})"
                  f"   expose {'YES' if e['caught'] else 'no ':3} ({e['tests']}; {e['control']:.2f}, {e['control5']:.2f})")
    for k in ("guard", "expose"):
        s = lambda f: sum(r[k][f] for r in kept)
        print(f"  {k}: caught {s('caught')} of {len(kept)}; random average {s('control'):.1f}; five times as many {s('control5'):.1f}")

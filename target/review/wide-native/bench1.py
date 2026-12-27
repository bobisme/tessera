"""bench1.py TESSERA [size|run]: size, build time and speed of each trial of trial1.py and trial2.py."""
import json, os, random, statistics, subprocess, sys
T = sys.argv[1]
WHAT = sys.argv[2:] or ["size", "run"]
ROOT = "/home/bob/src/tessera/.maw/workspaces/wide-code/"
D = "/home/bob/src/tessera/target/review/wide-native/bench/"
os.makedirs(D, exist_ok=True)
rng = random.Random(1)
def data(name, make):
    path = D + name
    if not os.path.exists(path):
        open(path, "w").write(make())
    return path
data("runs.csv", lambda: "bench,ms\n" + "".join(f"g{i % 50},{rng.random() * 100:.3f}\n" for i in range(300_000)))
data("doc2.json", lambda: json.dumps([json.dumps([{"id": i, "name": f"n{i}", "xs": [i, i * 3, 1.5], "ok": i % 2 == 0} for i in range(9_000)])]))
data("ints.json", lambda: json.dumps([[rng.randrange(-10**6, 10**6) for _ in range(1_000_000)]]))
data("vec.json", lambda: json.dumps([[rng.randrange(-10**6, 10**6) for _ in range(1_000_000)]] * 2))
R = "use std.math (remainder)\n"
SOURCES = {
    "sum fold": ("main(n: Int) → Int ← fold((s, i) ↦ s + i, 0, 1..=n)\n", "[10000000]"),
    "quotients": ("main(n: Int) → Int ← fold((s, i) ↦ quotient(s × 31 + i, 37), 7, 1..=n)\n", "[10000000]"),
    "collatz": (R + "steps(n) ← foldWhile((s, i) ↦ if s.0 = 1 then Stop(s) else Continue(if remainder(s.0, 2) = 0 then (quotient(s.0, 2), s.1 + 1) else (3 × s.0 + 1, s.1 + 1)), (n, 0), 1..=1000)\nmain(n: Int) → Int ← fold((m, i) ↦ m + steps(i).1, 0, 1..=n)\n", "[60000]"),
    "sum of a Seq": ("main(xs: Seq Int) → Int ← fold((s, i) ↦ s + sum(xs) × i, 0, 1..=200)\n", "@ints.json"),
    "map, filter": ("main(xs: Seq Int) → Int ← fold((s, i) ↦ s + length(filter(x ↦ x > 1000, map(x ↦ x × x + i, xs))), 0, 1..=20)\n", "@ints.json"),
    "dot product": ("main(xs: Vec Int n, ys: Vec Int n) → Int ← sum(xs × ys + xs)\n", "@vec.json"),
    "sort": ("main(xs: Seq Int) → Int ← fold((s, i) ↦ s + sort(map(x ↦ x × i, xs))[i], 0, 1..=4)\n", "@ints.json"),
    "rows": ("type Row ← ⟨a: Int ∥ b: Int⟩\nmain(xs: Seq Int) → Int ← sum(map(r ↦ r.a × 3 - r.b, map(x ↦ ⟨a: x ∥ b: x + 1⟩, xs)))\n", "@ints.json"),
    "std-json": ("@examples/std-json.tes", "@doc2.json"),
    "csv-totals": ("@examples/csv-totals.tes", None),
    "tstat": ("@examples/packages/tstat/src/main.tes", None),
}
GRANTS = ["--args", "--stdout", f"--fs-root={D}", "--read=runs.csv", "--"]
ARGS = {"csv-totals": [f"--fs-root={D}", "--read=runs.csv", "--stdout"], "tstat": [*GRANTS, "summary", "runs.csv", "--by", "bench", "--value", "ms"]}
VARIANTS = ["", "exit", "join", "join,soft", "join,soft,band", "join,soft,band,compare"]
def build(name, source, variant):
    path = ROOT + source[1:] if source.startswith("@") else D + name.replace(" ", "-").replace(",", "") + ".tes"
    if not source.startswith("@"):
        open(path, "w").write(source)
    exe = D + name.replace(" ", "-").replace(",", "") + "." + (variant or "base").replace(",", "-")
    if os.path.exists(exe): os.unlink(exe)
    env = dict(os.environ, WIDE_TRIAL=variant or "none")
    best = None
    for i in range(5 if "size" in WHAT else 1):
        if os.path.exists(exe): os.unlink(exe)
        r = subprocess.run(["taskset", "-c", "22", T, "build", path, "-o", exe], capture_output=True, text=True, env=env)
        if r.returncode:
            return None, (r.stderr or r.stdout)[:200]
        line = [l for l in r.stderr.splitlines() if l.startswith("trial:")][-1].replace(",", "").split()
        got = (int(line[2]), float(line[6]), float(line[9]))
        best = got if best is None else (got[0], min(best[1], got[1]), min(best[2], got[2]))
    return exe, best
def perf(exe, name, text):
    command = [exe] + ARGS.get(name, ["-"])
    given = open(D + text[1:]) if text and text.startswith("@") else subprocess.DEVNULL if text is None else None
    r = subprocess.run(["taskset", "-c", "21", "perf", "stat", "-x,", "-e", "instructions:u,cycles:u", *command], stdin=given if given is not None else None, input=text if given is None else None, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    n = [int(l.split(",")[0]) for l in r.stderr.splitlines() if "instructions:u" in l or "cycles:u" in l]
    assert r.returncode == 0 and len(n) == 2, (exe, r.returncode, r.stderr[-300:], r.stdout[-100:])
    return n, r.stdout
rows = {}
print(f"{'':14}{'variant':20}{'exe':>9}{'code':>8}{'emit ms':>9}{'2nd':>7} | instructions  cycles")
ONLY = os.environ.get("ONLY")
for name, (source, text) in SOURCES.items():
    if ONLY and name not in ONLY.split(";"): continue
    exes = {}
    for v in VARIANTS + (["copy", "join,copy"] if "size" in WHAT else []):
        exe, got = build(name, source, v)
        if exe is None:
            print(name, v, "NOT BUILT", got); continue
        exes[v] = (exe, got)
    if "" not in exes: continue
    taken = {v: [] for v in exes if "copy" not in v}
    if "run" in WHAT:
        outs = set()
        for i in range(9):
            for v in random.sample(sorted(taken), len(taken)):
                n, out = perf(exes[v][0], name, text)
                taken[v].append(n); outs.add(out)
        assert len(outs) == 1, (name, len(outs))
    base = None
    for v, (exe, got) in exes.items():
        line = f"{name:14}{v or 'today':20}{os.path.getsize(exe):>9}{got[0]:>8}{got[1]:>9.1f}{got[2]:>7.1f}"
        if taken.get(v):
            ins, cyc = min(x[0] for x in taken[v]), min(x[1] for x in taken[v])
            base = base or (ins, cyc)
            line += f" | {ins / base[0]:.4f}  {cyc / base[1]:.3f}"
        print(line, flush=True)
        rows[f"{name}|{v}"] = [os.path.getsize(exe), *got, *( [ins / base[0], cyc / base[1]] if taken.get(v) else [])]
json.dump(rows, open(D + "../bench1.json", "w"), indent=1)

"""bench4.py TESSERA: the band with the results of the data flow. Uses bench1.py's programs."""
import json, os, random, re, subprocess, sys
sys.argv = [sys.argv[0], sys.argv[1], "none"]
import importlib.util
os.environ["ONLY"] = "-"
spec = importlib.util.spec_from_file_location("b", "/home/bob/src/tessera/target/review/wide-native/bench1.py")
b = importlib.util.module_from_spec(spec)
spec.loader.exec_module(b)
OUT = b.D + "sets/"
os.makedirs(OUT, exist_ok=True)
V = {"today": ("none", False), "apart": ("apart", True), "general": ("apart,begin", True), "today again": ("none", False)}
ROUNDS = int(os.environ.get("ROUNDS", "15"))
print(f"{'':14}{'':14}{'code':>9} {'emit':>7} | instructions  cycles")
rows = {}
for name, (source, text) in b.SOURCES.items():
    path = b.ROOT + source[1:] if source.startswith("@") else b.D + name.replace(" ", "-").replace(",", "") + ".tes"
    if not source.startswith("@"): open(path, "w").write(source)
    key = name.replace(" ", "-").replace(",", "")
    dump, exe = OUT + key + ".ssa", OUT + key
    for p in (dump, exe):
        if os.path.exists(p): os.unlink(p)
    r = subprocess.run([b.T, "build", path, "-o", exe, "--dump-ssa", dump], capture_output=True, text=True)
    if r.returncode:
        print(name, "NOT BUILT", r.stderr[:200]); continue
    subprocess.run(["python3", b.D + "../wide1.py", dump], env=dict(os.environ, WIDE_OUT=OUT[:-1]), capture_output=True)
    exes = {}
    for v, (trial, flow) in V.items():
        exe = OUT + key + "." + v.replace(" ", "-").replace(",", "")
        env = dict(os.environ, WIDE_TRIAL=trial)
        if flow: env["WIDE_SET"] = OUT + key + ".set"
        best = None
        for i in range(3):
            if os.path.exists(exe): os.unlink(exe)
            r = subprocess.run([b.T, "build", path, "-o", exe], capture_output=True, text=True, env=env)
            assert r.returncode == 0, r.stderr
            line = [l for l in r.stderr.splitlines() if l.startswith("trial:")][-1].replace(",", "").split()
            best = min(best or 1e9, float(line[6]) + float(line[9]))
            if v == "apart" and i == 0: print("   ", [l for l in r.stderr.splitlines() if l.startswith("apart:")], line[5:11])
        size = os.path.getsize(exe)
        exes[v] = (exe, int(line[2]), best)
    taken, outs = {v: [] for v in exes}, set()
    for i in range(ROUNDS):
        for v in random.sample(sorted(exes), len(exes)):
            n, out = b.perf(exes[v][0], name, text)
            taken[v].append(n); outs.add(out)
    assert len(outs) == 1, name
    base = None
    for v, (exe, code, ms) in exes.items():
        got = (min(x[0] for x in taken[v]), min(x[1] for x in taken[v]))
        base = base or (got, code)
        rows[f"{name}|{v}"] = [code, ms, got[0] / base[0][0], got[1] / base[0][1]]
        print(f"{name:14}{v:14}{code:>9} {ms:>7.1f} | {got[0] / base[0][0]:.4f}  {got[1] / base[0][1]:.3f}   code {code / base[1]:.3f}  file {os.path.getsize(exe)}", flush=True)
json.dump(rows, open(b.D + "../bench9.json", "w"), indent=1)

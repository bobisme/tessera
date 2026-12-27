"""dumps.py TESSERA ROOT: SSA dump, size and build stages of the programs of the design."""
import glob, json, os, subprocess, sys
T, ROOT = sys.argv[1:3]
OUT = "/home/bob/src/tessera/target/review/wide-native/dumps/"
os.makedirs(OUT, exist_ok=True)
names = {"tstat": "examples/packages/tstat/src/main.tes", "std-json": "examples/std-json.tes", "csv-totals": "examples/csv-totals.tes", "word-count": "examples/std-word-count.tes", "field-count": "examples/field-count.tes"}
paths = {k: f"{ROOT}/{v}" for k, v in names.items() if os.path.exists(f"{ROOT}/{v}")}
for f in sorted(glob.glob(f"{ROOT}/tests/user-programs/*/*.tes")):
    paths["user-" + os.path.basename(f)[:-4]] = f
rows = {}
for name, path in paths.items():
    exe, dump = OUT + name + ".exe", OUT + name + ".ssa"
    for p in (exe, dump):
        if os.path.exists(p):
            os.unlink(p)
    r = subprocess.run([T, "build", path, "-o", exe, "--dump-ssa", dump, "--build-timings"], capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=300)
    if r.returncode:
        print(name, "NOT BUILT", (r.stderr or r.stdout)[:160].replace("\n", " "))
        continue
    stages = next((json.loads(l)["stages_ns"] for l in r.stderr.splitlines() if l.startswith("{")), {})
    rows[name] = {"exe": os.path.getsize(exe), "ms": {k: round(v / 1e6, 1) for k, v in stages.items()}}
json.dump(rows, open(OUT + "rows.json", "w"), indent=1)
print(len(rows), "built")
for n in ("tstat", "std-json", "csv-totals", "word-count", "field-count"):
    print(n, rows.get(n))

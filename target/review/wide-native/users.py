"""users.py: size and emit time of today's code and of the code with a general copy, for the programs in users.txt and three
larger ones; the latter also with facts about lengths and indexes (FACTS of wide1.py)."""
import json, os, statistics, subprocess
W = "/home/bob/src/tessera/target/review/wide-native/"
T = "/home/bob/src/tessera/.maw/workspaces/wide-code/target/release/tessera"
D = W + "users/"
os.makedirs(D, exist_ok=True)
ROOT = "/home/bob/src/tessera/.maw/workspaces/wide-code/"
import glob
paths = sorted(p for p in glob.glob(ROOT + "tests/user-programs/*/*.tes"))
big = ["examples/std-json.tes", "examples/csv-totals.tes", "examples/packages/tstat/src/main.tes"]
def build(path, exe, env):
    best = None
    for _ in range(3):
        if os.path.exists(exe): os.unlink(exe)
        r = subprocess.run(["taskset", "-c", "22", T, "build", path, "-o", exe, *env.get("ARGS", [])], capture_output=True, text=True, env=dict(os.environ, **{k: v for k, v in env.items() if k != "ARGS"}))
        if r.returncode: return None, r.stderr[-200:]
        line = [l for l in r.stderr.splitlines() if l.startswith("trial:")]
        if not line: return (os.path.getsize(exe), 0, 0), r.stderr
        words = line[-1].replace(",", "").split()
        got = (os.path.getsize(exe), int(words[2]), float(words[6]) + float(words[9]))
        best = got if best is None else (*got[:2], min(best[2], got[2]))
    return best, r.stderr
rows = []
names = {l.split()[0] for l in open(W + "users.txt") if l.strip()}
paths = [p for p in paths if "user-" + os.path.basename(p)[:-4] in names]
for path in paths + big:
    full = path if path.startswith("/") else ROOT + path
    if not os.path.exists(full): full = "/home/bob/src/tessera/" + path
    exe = D + path.strip("/").replace("/", "_")[-60:-4]
    ssa = exe + ".ssa"
    if os.path.exists(ssa): os.unlink(ssa)
    got, err = build(full, exe, {"WIDE_TRIAL": "none"})
    if got is None:
        print("NOT BUILT", path, err); continue
    if os.path.exists(exe): os.unlink(exe)
    subprocess.run([T, "build", full, "-o", exe, "--dump-ssa", ssa], capture_output=True)
    line = [path[-34:], got]
    for facts in (["", "1", "2"] if path in big else [""]):
        env = dict(os.environ, WIDE_OUT=D[:-1])
        if facts: env["FACTS"] = facts
        subprocess.run(["python3", W + "wide1.py", ssa], env=env, capture_output=True)
        two, err = build(full, exe, {"WIDE_TRIAL": "apart", "WIDE_SET": exe + ".set"})
        if two is None:
            print("NOT BUILT apart", path, err); break
        entries = sum(int(l.split()[1]) for l in err.splitlines() if " entries" in l)
        line.append((*two, entries))
    rows.append(line)
    if path in big: print(path, line[1:], flush=True)
json.dump(rows, open(W + "users.json", "w"), indent=1)
small = [r for r in rows if len(r) == 3]
for name, at in (("file", 0), ("code", 1), ("emit ms", 2)):
    a, b = [r[1][at] for r in small], [r[2][at] for r in small]
    print(f"{len(small)} user programs, {name}: median {statistics.median(a):.1f} -> {statistics.median(b):.1f}, largest {max(a):.1f} -> {max(b):.1f}, sum x{sum(b) / sum(a):.2f}")
print("with no entry:", sum(r[2][3] == 0 for r in small), "entries, median", statistics.median(r[2][3] for r in small))

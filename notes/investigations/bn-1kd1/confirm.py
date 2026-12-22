"""Check results.json with the ordinary test command only.

1. score.py kept one status per test table, so it could miss that existing tests catch a bug. Use the exit status instead.
2. Run each catching test alone, with a long time limit, and show why it fails.
"""
import json, os, re, subprocess, sys, tempfile
T, DIRS = "/tmp/opencode/bin/tessera", {"real": "/tmp/opencode/ported", "planted": "/tmp/opencode/pairs"}
rows = json.load(open(sys.argv[1]))


def run(source):
    with tempfile.TemporaryDirectory(dir="/dev/shm") as d:
        open(d + "/m.tes", "w").write(source)
        r = subprocess.run([T, "test", d + "/m.tes"], capture_output=True, text=True, timeout=300)
        return r.returncode, r.stdout + r.stderr


strip = lambda s: re.sub(r'^test .*?(?=^\S(?!.*⇒)|\Z)', '', s, flags=re.M | re.S)
kept = []
for r in rows:
    d = f"{DIRS[r['set']]}/{r['id']}/"
    fixed, buggy = open(d + "fixed.tes").read().rstrip("\n") + "\n", open(d + "buggy.tes").read().rstrip("\n") + "\n"
    ok = run(fixed)[0] == 0
    missed = ok and run(buggy)[0] == 0
    if missed == ("drop" in r):
        print("CHANGED", r["set"], r["id"], "missed by existing tests:", missed)
    if not missed or "drop" in r:
        continue
    kept.append(r)
    for k, other, own in (("guard", buggy, fixed), ("expose", fixed, buggy)):
        for i, t in enumerate(r[k].get("catching", [])):
            a, b = run(own + "\n" + t + "\n"), run(other + "\n" + t + "\n")
            name = re.search(r'^test "([^"]+)"', t, re.M).group(1)
            why = b[1].split(f'FAIL src/m::test "{name}"', 1)
            why = why[1].strip().split("\n")[0] if len(why) == 2 else "NOT A FAILURE"
            print(f"{r['id']:14} {k:6} {'ok ' if a[0] == 0 and b[0] else 'BAD'} {t.split(chr(10))[-1].strip()[:150]}\n{'':26}{why[:200]}")
for s in DIRS:
    mine = [r for r in kept if r["set"] == s]
    print(f"\n{s}: {len(mine)} bugs missed by existing tests")
    for k in ("guard", "expose"):
        f = lambda key: sum(r[k][key] for r in mine)
        print(f"  {k}: caught {f('caught')}; random average {f('control'):.2f}; five times as many {f('control5'):.2f}; tests written {f('tests')}")

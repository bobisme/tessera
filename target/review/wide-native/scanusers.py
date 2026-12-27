"""scanusers.py LIMIT [NAME...]: the user programs with their cases (tests/user-programs/*/*.json). Values beyond LIMIT leave 64 bits,
so ordinary runs go over and hold large Ints. Compared with the expected output; SCAN sets the mode."""
import collections, glob, json, os, shutil, subprocess, sys, tempfile
ROOT = "/home/bob/src/tessera/.maw/workspaces/int-scan/"
T = ROOT + "target/release/tessera"
D = "/home/bob/src/tessera/target/review/wide-native/scan/users/"
os.makedirs(D, exist_ok=True)
LIMIT, only = sys.argv[1], sys.argv[2:]
SCAN = os.environ.get("SCAN", f"keep,stats,limit={LIMIT}")
def raw(v): return v.encode() if isinstance(v, str) else bytes(v or [])
total = collections.Counter()
for path in sorted(glob.glob(ROOT + "tests/user-programs/*/*.tes")):
    name = os.path.basename(path)[:-4]
    if only and name not in only: continue
    exe = D + name
    if os.path.exists(exe): os.unlink(exe)
    env = dict(os.environ, WIDE_TRIAL=os.environ.get("WIDE_TRIAL", "apart,real"))
    if LIMIT != "0": env["WIDE_LIMIT"] = LIMIT
    r = subprocess.run([T, "build", path, "-o", exe, *os.environ.get("BUILD", "").split()], capture_output=True, text=True, env=env)
    if r.returncode:
        print(name, "NOT BUILT", r.stderr[-200:]); total["not built"] += 1; continue
    for at, case in enumerate(json.load(open(path[:-4] + ".json"))):
        folder = tempfile.mkdtemp(dir=D)
        for f, content in case.get("files", {}).items(): open(folder + "/" + f, "wb").write(raw(content))
        try:
            got = subprocess.run([exe, *case["arguments"]], input=raw(case.get("input")), capture_output=True, cwd=folder, timeout=120, env=dict(os.environ, TESSERA_SCAN=SCAN))
            out, err, status = got.stdout.decode("utf8", "replace"), got.stderr.decode("utf8", "replace"), got.returncode
        except subprocess.TimeoutExpired:
            out, err, status = "", "timeout", 124
        shutil.rmtree(folder)
        want = raw(case.get("stdout")).decode("utf8", "replace")
        over = "first scan" in err
        same = (out, status) == (want, case["status"])
        note = [l[7:] for l in err.splitlines() if l.startswith("large:") and "Seen" not in l]
        total["same" if same else "different", "went over" if over else "stayed"] += 1
        if not same: print(f"{name} case {at}: status {status}, wanted {case['status']}; {note} {[l for l in err.splitlines() if not l.startswith('large:')][:2]}\n    got  {out[:230]!r}\n    want {want[:230]!r}", flush=True)
print(LIMIT, dict(total))

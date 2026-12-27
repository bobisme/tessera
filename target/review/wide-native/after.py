"""after.py: how fast a program is once it has gone over, against the evaluator. CPU time a turn, least of 7, on one CPU."""
import importlib.util, os, subprocess
W = "/home/bob/src/tessera/target/review/wide-native/"
T = "/home/bob/src/tessera/.maw/workspaces/wide-code/target/release/tessera"
OLD = "/home/bob/src/tessera/.maw/workspaces/array-steps/target/release/tessera"
D = W + "after/"
os.makedirs(D, exist_ok=True)
BIG = 4611686018427387904
P = {
    # Every turn works on large Ints.
    "always large": (f"main(n: Int) → Int ← fold((s, i) ↦ s + i × {BIG}, 0, 1..=n)\n", 300_000),
    # One large Int at the start, then a long loop of small ones.
    "one large, sum": (f"main(n: Int, k: Int) → (Int, Int) ←\n  big ← fold((s, i) ↦ s × 3 + i, 1, 1..=k)\n  (big, fold((s, i) ↦ quotient(s × 31 + i, 37), 7, 1..=n))\n", 3_000_000),
    "large product": ("main(n: Int) → Int ← length(f\"{product(1..=n)}\")\n", 3_000),
}
def cpu(cmd, text):
    pid = os.fork()
    if pid == 0:
        os.sched_setaffinity(0, {21})
        r, w = os.pipe()
        os.write(w, text.encode()); os.close(w)
        os.dup2(r, 0)
        os.dup2(os.open("/dev/null", os.O_WRONLY), 1)
        os.execv(cmd[0], cmd)
    _, status, used = os.wait4(pid, 0)
    assert status == 0, (cmd, text, status)
    return used.ru_utime + used.ru_stime
for name, (source, n) in P.items():
    exe = D + name.replace(" ", "-").replace(",", "")
    open(exe + ".tes", "w").write(source)
    for p in (exe, exe + ".ssa"):
        if os.path.exists(p): os.unlink(p)
    r = subprocess.run([T, "build", exe + ".tes", "-o", exe, "--dump-ssa", exe + ".ssa"], capture_output=True, text=True)
    assert r.returncode == 0, r.stderr
    subprocess.run(["python3", W + "wide1.py", exe + ".ssa"], env=dict(os.environ, WIDE_OUT=D[:-1]), capture_output=True)
    os.unlink(exe)
    r = subprocess.run([T, "build", exe + ".tes", "-o", exe], capture_output=True, text=True, env=dict(os.environ, WIDE_TRIAL="apart,real", WIDE_SET=exe + ".set"))
    assert r.returncode == 0, r.stderr
    two = "k: Int" in source
    inputs = {k: [f"[{m}, {k}]" for m in (n, 1)] for k in (30, 60)} if two else {0: [f"[{m}]" for m in (n, 1)]}
    for k, (long, short) in inputs.items():
        a = subprocess.run([exe, "-"], input=long, capture_output=True, text=True)
        b = subprocess.run([OLD, "run", exe + ".tes", "-"], input=long, capture_output=True, text=True)
        ns = {}
        for tag, cmd in (("native", [exe, "-"]), ("run", [OLD, "run", exe + ".tes", "-"])):
            ns[tag] = (min(cpu(cmd, long) for _ in range(7)) - min(cpu(cmd, short) for _ in range(7))) / n * 1e9
        print(f"{name:16} k={k:3} {'same' if a.stdout == b.stdout else 'DIFFERENT ' + a.stdout[-60:] + a.stderr[-100:] + b.stderr[-100:]}: native {ns['native']:8.1f} ns a turn, evaluator {ns['run']:8.1f} ns", flush=True)

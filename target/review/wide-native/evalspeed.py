"""evalspeed.py TESSERA: the same loops in native code and in the evaluator (tessera run), CPU time on one CPU, least of several runs."""
import os, subprocess, sys
T = sys.argv[1]
D = "/home/bob/src/tessera/target/review/wide-native/speed/"
os.makedirs(D, exist_ok=True)
P = {
    "sum of 1..n": ("main(n: Int) → Int ← fold((s, i) ↦ s + i, 0, 1..=n)\n", 3_000_000),
    "sum of quotients": ("main(n: Int) → Int ← fold((s, i) ↦ quotient(s × 31 + i, 37), 7, 1..=n)\n", 3_000_000),
    "collatz": ("use std.math (remainder)\nsteps(n) ← foldWhile((s, i) ↦ if s.0 = 1 then Stop(s) else Continue(if remainder(s.0, 2) = 0 then (quotient(s.0, 2), s.1 + 1) else (3 × s.0 + 1, s.1 + 1)), (n, 0), 1..=1000)\nmain(n: Int) → Int ← fold((m, i) ↦ m + steps(i).1, 0, 1..=n)\n", 20_000),
    "map and filter": ("main(n: Int) → Int ← length(filter(x ↦ x > 1000, map(x ↦ x × x + 1, 1..=n)))\n", 2_000_000),
    "count in a map": ("use std.math (remainder)\nuse std.collections (mapUpdate, mapFromEntries)\nmain(n: Int) → Int ← length(fold((m, i) ↦ mapUpdate(remainder(i × 7919, 1000), 0, c ↦ c + 1, m), mapFromEntries([(0, 0)]), 1..=n))\n", 500_000),
    "build a text": ("main(n: Int) → Int ← length(fold((t, i) ↦ f\"{t}{i}\", \"\", 1..=n))\n", 500_000),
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
    return used.ru_utime + used.ru_stime if status == 0 else None
for name, (source, n) in P.items():
    path = D + name.replace(" ", "-") + ".tes"
    open(path, "w").write(source)
    exe = path[:-4]
    if os.path.exists(exe): os.unlink(exe)
    r = subprocess.run([T, "build", path, "-o", exe], capture_output=True, text=True)
    if r.returncode:
        print(name, "NOT BUILT", (r.stderr or r.stdout)[:200].strip()); continue
    out = {}
    for tag, cmd in (("native", [exe, "-"]), ("run", [T, "run", path, "-"])):
        for m in (n, 1):
            got = [cpu(cmd, f"[{m}]") for _ in range(7)]
            out[tag, m] = min(got) if None not in got else None
    if None in out.values():
        print(name, "FAILED", out); continue
    # Large counts for native, so that the start does not decide.
    big = n * 20
    got = [cpu([exe, "-"], f"[{big}]") for _ in range(5)]
    if None in got:
        big, got = n, [out["native", n]]
    native = (min(got) - out["native", 1]) / big * 1e9
    run = (out["run", n] - out["run", 1]) / n * 1e9
    print(f"{name:18} native {native:7.2f} ns a turn, evaluator {run:8.1f} ns, {run / native:6.0f} times", flush=True)

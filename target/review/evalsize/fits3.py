"""fits3.py WORKSPACE: time and memory of programs whose Ints fit, with and without the evaluator, in turns on one CPU."""
import os, resource, statistics, subprocess, sys
S = f"/home/bob/src/tessera/.maw/workspaces/{sys.argv[1]}/"
D = S + "target/fits/"
os.makedirs(D, exist_ok=True)
million = "[[" + ",".join(str(i % 1000) for i in range(3_000_000)) + "]]"
PROGRAMS = {
    "sum": ("main(xs: Seq Int) → Int ← sum(xs)\n", million),
    "scale": ("main(xs: Seq Int) → Int ← length(filter(x ↦ x × 3 > 1000, map(x ↦ x × x + 1, xs)))\n", million),
    "loop": ("main(n: Int) → Int ← fold((s, i) ↦ quotient(s × 31 + i, 37), 7, 1..=n)\n", "[30000000]"),
    "small": ("main(n: Int) → Int ← n + 1\n", "[1]"),
}
def once(exe, path):
    pid = os.fork()
    if pid == 0:
        os.sched_setaffinity(0, {20})
        os.dup2(os.open(path, os.O_RDONLY), 0)
        os.dup2(os.open("/dev/null", os.O_WRONLY), 1)
        os.execv(exe, [exe, "-"])
    _, status, used = os.wait4(pid, 0)
    assert status == 0, exe
    return used.ru_utime + used.ru_stime, used.ru_maxrss
for name, (source, text) in PROGRAMS.items():
    path, given = D + name + ".tes", D + name + ".in"
    open(path, "w").write(source)
    open(given, "w").write(text)
    exes = []
    for tag, more in (("with", []), ("without", ["--no-large-int"])):
        exe = D + name + "-" + tag
        if os.path.exists(exe):
            os.unlink(exe)
        r = subprocess.run([S + "target/release/tessera", "build", path, "-o", exe, *more], capture_output=True, text=True)
        assert r.returncode == 0, r.stderr
        exes.append(exe)
        if tag == "with" and "also contains" not in r.stdout:
            print(name, "has no second run")
    runs = 31 if name != "small" else 301
    got = [[], []]
    for i in range(runs):
        for k in ((0, 1) if i % 2 else (1, 0)):
            got[k].append(once(exes[k], given))
    t = [statistics.median(x[0] for x in g) for g in got]
    m = [statistics.median(x[1] for x in g) for g in got]
    print(f"{name:6} with {t[0] * 1e3:9.2f} ms {m[0]:8.0f} KB   without {t[1] * 1e3:9.2f} ms {m[1]:8.0f} KB   ratio {t[0] / t[1]:.3f}  load {os.getloadavg()[0]:.0f}", flush=True)

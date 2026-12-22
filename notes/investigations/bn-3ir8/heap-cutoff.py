"""Heap against radix by k/n: median ms of `sort -> take k -> sum` minus `sum`. LLVM and Cranelift, CPU 6."""
import os, pathlib, random, statistics as st, subprocess as s, time
B = pathlib.Path("/tmp/opencode/ns/bench"); R = "/tmp/opencode/ns"
os.sched_setaffinity(0, {6})
def build(d, b, body, x):
    x.unlink(missing_ok=True)
    f = B / "cut.tes"; f.write_text("f(x) ← " + body + "\n")
    q = s.run([f"{R}/{d}/tessera", "build", str(f), "--backend", b, "--runtime-dir", f"{R}/{d}/pkg",
               "--runtime-requirement", f"{R}/{d}/req.json", "-o", str(x)], capture_output=True, text=True)
    assert q.returncode == 0, q.stderr
def run(x, i):
    with open(i) as h:
        t = time.perf_counter_ns(); o = s.run([x], stdin=h, capture_output=True); t = time.perf_counter_ns() - t
    assert o.returncode == 0, o.stderr
    return t / 1e6, o.stdout
print("load", os.getloadavg())
for b in ("llvm", "cranelift"):
    build("heap2", b, "sum x", B / f"cut-sum-{b}")
    for n in (32000, 1000000):
        for den in (256, 64, 32, 16, 8, 4, 2):
            k = n // den; xs = {}
            for d in ("heap2", "nosparse2"):
                xs[d] = B / f"cut-{d}-{b}"; build(d, b, f"x → sort → take {k} → sum", xs[d])
            line = f"{b:9} n={n:<8} k=n/{den:<4}"
            # sorted input never enters the heap again; reversed input replaces its top every time
            for sh in ("random", "distinct", "sorted", "reversed", "few"):
                i = B / f"{sh}-{n}-19871"; t = {"heap2": [], "nosparse2": [], "sum": []}; ref = None
                for r in range(12 if n < 10**6 else 8):
                    for name, x in [*xs.items(), ("sum", B / f"cut-sum-{b}")]:
                        ms, o = run(x, i); r and t[name].append(ms)
                        if name != "sum": ref = ref or o; assert o == ref
                base = st.median(t["sum"])
                line += f" | {sh[:8]} {st.median(t["heap2"])-base:6.2f} {st.median(t["nosparse2"])-base:6.2f}"
            print(line, flush=True)

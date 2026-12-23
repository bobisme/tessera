#!/usr/bin/env python3
"""Time whole `tessera build` runs, alternating between linkers, on one CPU.

    time_builds.py TESSERA RUNTIME REQUIREMENT WORK [CPU]

WORK must be new.
"""
import json, os, pathlib, random, statistics, subprocess, sys, time

TESSERA, RT, REQ, WORK = (pathlib.Path(p).resolve() for p in sys.argv[1:5])
os.sched_setaffinity(0, {int(sys.argv[5]) if len(sys.argv) > 5 else 16})
REPO = pathlib.Path(__file__).resolve().parents[2]
WORK.mkdir(parents=True)
ONE = REPO / "performance/self-link/one.tes"
SOURCES = {"one": (ONE, []), "words": (REPO / "examples/std-word-count.tes", []),
           "json": (REPO / "examples/std-json.tes", []),
           "tstat": (REPO / "examples/packages/tstat", ["--native-effects"])}
WAYS = {"builtin": ("", "builtin"), "cc + mold": ("/usr/bin", "mold"), "cc + system ld": ("/usr/bin", "system")}
rng = random.Random(3)
print("load", os.getloadavg())
for name, (source, flags) in SOURCES.items():
    for backend in ("cranelift", "llvm"):
        rounds = 40 if name != "tstat" else 12
        wall, link, checks = ({w: [] for w in WAYS} for _ in range(3))
        sizes = {}
        for r in range(rounds + 1):
            for w in rng.sample(list(WAYS), len(WAYS)):
                path, linker = WAYS[w]
                out = WORK / "out"
                out.unlink(missing_ok=True)
                t = time.perf_counter()
                p = subprocess.run([TESSERA, "build", source, "-o", out, "--backend", backend, "--runtime-dir", RT, "--runtime-requirement", REQ,
                                    "--linker", linker, "--build-timings", *flags], capture_output=True, text=True,
                                   env={"PATH": path})
                t = time.perf_counter() - t
                if p.returncode:
                    sys.exit(f"{name} {backend} {w}: {p.stderr[-1500:]}")
                sizes[w] = out.stat().st_size
                stages = next(json.loads(line)["stages_ns"] for line in (p.stdout + p.stderr).splitlines() if '"stages_ns"' in line)
                if r:
                    wall[w].append(t * 1e3)
                    link[w].append(stages["link_publish"] / 1e6)
                    checks[w].append(stages["runtime_validate"] / 1e6)
        for w in WAYS:
            v = sorted(wall[w])
            print(f"{name:6} {backend:10} {w:15} build median {statistics.median(v):6.1f}  p95 {v[int(len(v) * .95)]:6.1f}  min {v[0]:6.1f}"
                  f"  | link and install {statistics.median(link[w]):5.1f}  package check {statistics.median(checks[w]):4.1f} ms  output {sizes[w]}", flush=True)
print("load", os.getloadavg())

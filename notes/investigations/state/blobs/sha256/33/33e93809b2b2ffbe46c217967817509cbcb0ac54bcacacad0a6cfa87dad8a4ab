"""Stock and ordered native release CLI: fresh builds, standalone runs, edit loop."""
import json
import os
from pathlib import Path
from random import Random
from statistics import median
import subprocess as sp
import sys
import tempfile

from resident import data
from check import SOURCES, TESS, payload, result, stock_args

MODES = ("rust", "cranelift", "llvm")


def workloads():
    yield from data()
    rng = Random(63371)
    x = [rng.randint(-100, 100) for _ in range(8191)]
    y = x[::-1]
    for name, expected in [
        ("sum", sum(x)), ("squares", sum(i*i for i in x)),
        ("energy", sum(i*i for i in x)), ("filter", sum(i for i in x if i > 0)),
        ("fused", sum((i+3)*(i-2) for i in x)), ("dot", sum(a*b for a,b in zip(x,y))),
    ]:
        yield "new", name, "n=8191", x+y if name == "dot" else x, expected
    n = 23
    yield "new", "matmul", "m=23,k=23,n=23", x[:n*n]+y[:n*n], [
        [sum(x[i*n+k]*y[k*n+j] for k in range(n)) for j in range(n)] for i in range(n)]
    yield "new", "branch", "", [-11, -11], 0
    yield "new", "text", "", "猫a\u0301🦉λ", 10


def measure(timer, cmd, raw=b""):
    with tempfile.TemporaryFile() as f:
        f.write(raw)
        f.seek(0)
        p = sp.run([timer, *cmd], stdin=f, capture_output=True, timeout=120)
    log, stats = p.stderr.rsplit(b"\nMEASURE ", 1)
    if p.returncode or log:
        raise ValueError((cmd, p.returncode, log[:1000]))
    return p.stdout.decode().strip(), *map(int, stats.split())


def run(root):
    for key in ("TESSERA_NATIVE_REUSE", "TESSERA_NATIVE_REUSE_STATS"):
        os.environ.pop(key, None)
    runtime = root / "runtime"
    runtime.mkdir()
    spec = root / "requirement.json"
    spec.write_bytes(sp.check_output([TESS.parent / "examples/native-runtime-distribution",
                                     runtime, "runtime/native_cpu/package_core_v1.c"]))
    flags = ["--runtime-dir", runtime, "--runtime-requirement", spec]
    timer = root / "measure"
    sp.run(["cc", "-O2", "performance/backends/measure.c", "-o", timer], check=True)
    os.sched_setaffinity(0, {6})
    corpus = {}
    for tag, name, dims, xs, expected in workloads():
        corpus.setdefault(name, []).append((tag, stock_args(name, dims), payload(xs), expected))
    for name in [*corpus, "edit"]:
        for i in range(12):
            if name == "edit":
                source = root / "edit.tes"
                source.write_text(f"main(x) : Int → Int ← (x + {i+1}) * (x - {i+1}) + x\n")
                vectors = [("edit", [], b"7\n", 56-(i+1)**2)]
            else:
                source, vectors = SOURCES[name], corpus[name]
            paths = {}
            shift = i % len(MODES)
            for backend in MODES[shift:] + MODES[:shift]:
                exe = root / f"{name}-{backend}-{i}"
                _, wall, rss = measure(timer, [TESS, "build", source, "--backend", backend,
                                                "-o", exe, *([] if backend == "rust" else flags)])
                paths[backend] = exe
                print(json.dumps(dict(name=name, sample=i, backend=backend, tag="build",
                                      ns=wall, rss=rss, size=exe.stat().st_size)), flush=True)
            for j, (tag, args, raw, expected) in enumerate(vectors):
                shift = (i+j) % len(MODES)
                for backend in MODES[shift:] + MODES[:shift]:
                    out, wall, rss = measure(timer, [paths[backend], *args], raw)
                    if result(0, out, "") != expected:
                        raise ValueError((name, tag, backend, out[:100]))
                    print(json.dumps(dict(name=name, sample=i, backend=backend, tag=tag,
                                          ns=wall, rss=rss)), flush=True)
            for exe in paths.values():
                exe.unlink()


def summary(path):
    groups = {}
    for line in Path(path).read_text().splitlines():
        row = json.loads(line)
        rows = groups.setdefault((row["name"], row["tag"], row["backend"]), {})
        i = row["sample"]
        if i in rows:
            raise ValueError(row)
        rows[i] = row
    print("name tag backend first_ms median_ms p95_ms mad_pct peak_kib bytes ratio wins")
    names = dict.fromkeys(name for _, name, *_ in workloads())
    for name in [*names, "edit"]:
        tags = ["build", "original", "held", "new"] if name != "edit" else ["build", "edit"]
        for tag in tags:
            for backend in MODES:
                rows = groups.pop((name, tag, backend))
                if set(rows) != set(range(12)):
                    raise ValueError("incomplete grid")
                times = [rows[i]["ns"]/1e6 for i in range(1, 12)]
                if backend == "rust":
                    base = times
                med = median(times)
                print(name, tag, backend, f"{rows[0]['ns']/1e6:.4f}", f"{med:.4f}",
                      f"{max(times):.4f}", f"{100*median(abs(x-med) for x in times)/med:.2f}",
                      max(rows[i]["rss"] for i in range(1, 12)),
                      median(rows[i].get("size", 0) for i in range(1, 12)) or "-",
                      f"{med/median(base):.3f}", sum(x < y for x,y in zip(times,base)))
    if groups:
        raise ValueError("unexpected groups")


if __name__ == "__main__":
    if len(sys.argv) > 1:
        summary(sys.argv[1])
    else:
        with tempfile.TemporaryDirectory(dir="target") as tmp:
            run(Path(tmp).resolve())

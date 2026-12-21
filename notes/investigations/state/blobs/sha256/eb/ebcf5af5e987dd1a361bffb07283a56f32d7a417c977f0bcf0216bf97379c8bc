"""Standalone process measurements, including file input and result formatting."""
import json
import os
from pathlib import Path
from statistics import median
import subprocess as sp
import sys
import tempfile

MODES = ["cranelift", "llvm", "cranelift-fused", "llvm-fused"]
MAX = 2**63 - 1


def inputs():
    for n in [3, 4093, 65536, 1048576]:
        yield f"safe-{n}", [i % 31 - 15 for i in range(n)]
    yield "early-add", [MAX] + [0]*65535
    yield "late-add", [0]*65535 + [MAX]
    yield "priority", [2**62] + [0]*65534 + [MAX]
    yield "multiply", [2**62] + [0]*65535
    yield "sum", [2**61 - 2]*2 + [0]*65534


def run(root):
    os.sched_setaffinity(0, {6})
    release = Path("target/release").resolve()
    runtime = root / "runtime"
    runtime.mkdir()
    spec = root / "requirement.json"
    spec.write_bytes(sp.check_output([release / "examples/native-runtime-distribution",
                                     runtime, "runtime/native_cpu/package_core_v1.c"]))
    timer = root / "measure"
    sp.run(["cc", "-O2", "performance/backends/measure.c", "-o", timer], check=True)
    source = root / "fusion.tes"
    source.write_text("main(x,k) : Vec Int n × Int → Int ← sum ((x + k) * k)\n")
    cli = release / "tessera"
    for mode in MODES:
        dump = root / f"{mode}.ssa"
        sp.run([cli, "build", source, "--backend", mode.split("-")[0],
                "--runtime-dir", runtime, "--runtime-requirement", spec, "--dump-ssa", dump,
                "-o", root / mode, *(["--native-fusion"] if "-" in mode else [])],
               check=True, stdout=sp.DEVNULL)
        if ("fused_slot" in dump.read_text()) != ("-" in mode):
            raise ValueError(mode)
    for case, xs in inputs():
        data = root / "input.txt"
        data.write_text(" ".join(map(str, xs)) + " 2\n")
        oracle = sp.run([cli, "run", source, data], capture_output=True)
        if case.startswith("safe"):
            expected = (sum(xs) + 2*len(xs))*2
            if oracle.returncode or oracle.stdout.decode().strip() != f"⟨result: {expected}⟩":
                raise ValueError(oracle)
        elif oracle.returncode != 1 or b"overflow" not in oracle.stderr:
            raise ValueError(oracle)
        for i in range(12):
            shift = i % 4
            for mode in MODES[shift:] + MODES[:shift]:
                p = sp.run([timer, root / mode, data], capture_output=True, timeout=30)
                err, stats = p.stderr.rsplit(b"\nMEASURE ", 1)
                if (p.returncode, p.stdout, err) != (oracle.returncode, oracle.stdout, oracle.stderr):
                    raise ValueError((case, mode, p.stdout, err, oracle))
                wall, rss = map(int, stats.split())
                print(json.dumps(dict(case=case, n=len(xs), mode=mode, sample=i,
                                      wall_ns=wall, rss_kib=rss, exit=p.returncode)), flush=True)


def summary(path):
    groups = {}
    for line in Path(path).read_text().splitlines():
        r = json.loads(line)
        rows = groups.setdefault((r["case"], r["mode"]), {})
        if r["sample"] in rows:
            raise ValueError("duplicate")
        rows[r["sample"]] = r
    print("case mode median_ms p95_ms mad_pct peak_kib Mlanes_s wins")
    for case, xs in inputs():
        for mode in MODES:
            rows = groups.pop((case, mode))
            if set(rows) != set(range(12)):
                raise ValueError("incomplete")
            wall = [rows[i]["wall_ns"] for i in range(1, 12)]
            if mode == MODES[0]:
                baselines = {}
            if "-" not in mode:
                baselines[mode] = wall
            med = median(wall)
            mad = median(abs(t-med) for t in wall)
            print(case, mode, f"{med/1e6:.3f}", f"{max(wall)/1e6:.3f}", f"{100*mad/med:.2f}",
                  max(rows[i]["rss_kib"] for i in range(1, 12)),
                  f"{len(xs)*1000/med:.2f}" if case.startswith("safe") else "-",
                  sum(t < b for t, b in zip(wall, baselines[mode.split('-')[0]]))
                  if "-" in mode else "-")
    if groups:
        raise ValueError("unexpected case")


if __name__ == "__main__":
    if len(sys.argv) == 2:
        summary(sys.argv[1])
    else:
        with tempfile.TemporaryDirectory(dir="target") as tmp:
            run(Path(tmp).resolve())

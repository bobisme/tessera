"""End-to-end cost of native scalar snapshots, with fresh destinations."""
import json
import os
from pathlib import Path
from statistics import median
import subprocess as sp
import sys
import tempfile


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
    data = root / "input"
    data.write_text("41\n")
    for n in (1, 32, 256):
        source = root / f"chain-{n}.tes"
        source.write_text("main(x) : Int → Int ←\n  y0 ← x + 1\n" +
                          "".join(f"  y{i} ← y{i-1} + 1\n" for i in range(1, n)) +
                          f"  y{n-1}\n")
        expected = sp.check_output([release / "tessera", "run", source, data])
        if expected.decode().strip() != f"⟨result: {41+n}⟩":
            raise ValueError(expected)
        modes = []
        for backend in ("llvm", "cranelift"):
            for instrument in (False, True):
                exe = root / f"{n}-{backend}-{instrument}"
                sp.run([release / "tessera", "build", source, "--backend", backend,
                        "--runtime-dir", runtime, "--runtime-requirement", spec, "-o", exe,
                        *(["--native-snapshots"] if instrument else [])],
                       stdout=sp.DEVNULL, check=True)
                modes.append((backend, "off" if instrument else "ordinary", exe))
                if instrument:
                    modes.append((backend, "on", exe))
        reference = None
        for i in range(12):
            shift = i % len(modes)
            for backend, mode, exe in modes[shift:] + modes[:shift]:
                path = root / f"capture-{backend}-{n}-{i}.json"
                flags = ["--snapshot", path] if mode == "on" else []
                p = sp.run([timer, exe, data, *flags], capture_output=True, check=True)
                err, stats = p.stderr.rsplit(b"\nMEASURE ", 1)
                if p.stdout != expected or err:
                    raise ValueError((p.stdout, err))
                wall, rss = map(int, stats.split())
                size = 0
                if mode == "on":
                    capture = json.loads(path.read_bytes())
                    size = path.stat().st_size
                    values = [int(v["value"]) for v in capture["values"]]
                    if ([v for v in values if v > 41] != list(range(42, 42+n))
                            or capture["status"] != 0 or capture["failure"] is not None):
                        raise ValueError(capture)
                    if reference is not None and reference != capture:
                        raise ValueError("inconsistent snapshot")
                    reference = capture
                print(n, backend, mode, i, wall, rss, exe.stat().st_size, size, flush=True)


def summarize(path):
    groups = {}
    for line in Path(path).read_text().splitlines():
        n, backend, mode, i, *metrics = line.split()
        rows = groups.setdefault((int(n), backend, mode), {})
        if int(i) in rows:
            raise ValueError(line)
        rows[int(i)] = list(map(int, metrics))
    print("steps backend mode median_us p95_us mad_pct peak_kib exe_bytes json_bytes ratio slower")
    for n in (1, 32, 256):
        for backend in ("cranelift", "llvm"):
            for mode in ("ordinary", "off", "on"):
                rows = groups.pop((n,backend,mode))
                if set(rows) != set(range(12)):
                    raise ValueError(mode)
                wall,rss,exe,size = zip(*(rows[i] for i in range(1,12)))
                if mode == "ordinary":
                    base = wall
                med = median(wall)
                print(n, backend, mode, f"{med/1000:.2f}", f"{max(wall)/1000:.2f}",
                      f"{100*median(abs(x-med) for x in wall)/med:.2f}", max(rss),
                      median(exe), median(size), f"{med/median(base):.3f}",
                      sum(x>y for x,y in zip(wall,base)))
    if groups:
        raise ValueError("unexpected measurements")


if __name__ == "__main__":
    if len(sys.argv) == 2:
        summarize(sys.argv[1])
    else:
        with tempfile.TemporaryDirectory(dir="target") as tmp:
            run(Path(tmp).resolve())

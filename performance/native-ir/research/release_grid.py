"""Run from the repository root after building tessera and native-runtime-distribution."""
import json
import os
from pathlib import Path
import shutil
from statistics import median
import subprocess as sp
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from bench import workloads
from check import SOURCES, payload, result, stock_args

MODES = ("cranelift", "llvm")


def run(root):
    os.sched_setaffinity(0, {6})
    release = Path("target/release").resolve()
    runtime = root / "runtime"
    runtime.mkdir()
    spec = root / "requirement.json"
    spec.write_bytes(sp.check_output([
        release / "examples/native-runtime-distribution", runtime,
        "runtime/native_cpu/package_core_v1.c",
    ]))
    timer = root / "timer"
    sp.run(["cc", "-O2", "performance/backends/measure.c", "-o", timer], check=True)
    tools = root / "tools"
    tools.mkdir()
    for tool in ("cc", "ld", "as", "readelf", "clang-23"):
        (tools / tool).symlink_to(shutil.which(tool))
    env = dict(os.environ, PATH=str(tools), CUDA_VISIBLE_DEVICES="")
    cases = list(workloads())
    for i in range(12):
        offset = i % len(cases)
        for name, dims, xs, expected in cases[offset:] + cases[:offset]:
            for mode in MODES[::(-1 if i % 2 else 1)]:
                dst = root / f"{name}-{mode}-{i}"
                cmd = [timer, release / "tessera", "build", SOURCES[name], "--backend",
                       mode, "--runtime-dir", runtime, "--runtime-requirement", spec,
                       "--build-timings", "-o", dst]
                p = sp.run(cmd, env=env, capture_output=True, text=True, timeout=60)
                log, usage = p.stderr.rsplit("\nMEASURE ", 1)
                wall, rss = map(int, usage.split())
                row = dict(name=name, backend=mode, sample=i, wall_ns=wall, rss_kib=rss)
                if p.returncode:
                    if (dst.exists() or p.returncode != 1 or name != "text"
                            or log.strip() != "native SSA does not support input type String"):
                        raise RuntimeError((name, mode, p.returncode, log))
                    row["refusal"] = log.strip()
                else:
                    metrics = json.loads(log)
                    if metrics["backend"] != mode:
                        raise ValueError(metrics)
                    row.update(stages_ns=metrics["stages_ns"], size=dst.stat().st_size)
                    child = sp.run([dst, *stock_args(name, dims)], input=payload(xs),
                                   capture_output=True, env=env, timeout=15)
                    actual = result(child.returncode, child.stdout.decode().strip(), child.stderr.decode())
                    if actual != expected:
                        raise ValueError((name, mode, str(actual)[:100]))
                    dst.unlink()
                print(json.dumps(row), flush=True)


def summarize(path):
    groups = {(name, mode): {} for name, *_ in workloads() for mode in MODES}
    for line in Path(path).read_text().splitlines():
        row = json.loads(line)
        group = groups[row["name"], row["backend"]]
        if row["sample"] in group:
            raise ValueError("duplicate sample")
        group[row["sample"]] = row
    print("program backend first_ms median_ms p95_ms mad_pct peak_kib bytes frontend_ms lower_ms emit_ms link_ms status")
    for key, group in groups.items():
        if set(group) != set(range(12)):
            raise ValueError(key)
        refused = {r.get("refusal") for r in group.values()}
        if len(refused) != 1:
            raise ValueError((key, refused))
        if None not in refused:
            print(*key, *["-"]*10, "unsupported")
            continue
        rows = [group[i] for i in range(1, 12)]
        times = [r["wall_ns"] / 1e6 for r in rows]
        med = median(times)
        mad = 100 * median(abs(t-med) for t in times) / med
        status = "miss" if key[1] == "cranelift" and max(times) >= 50 else "measured"
        print(*key, *(f"{v:.3f}" for v in (group[0]["wall_ns"]/1e6, med, max(times), mad)),
              max(r["rss_kib"] for r in rows), median(r["size"] for r in rows),
              *(f"{median(r['stages_ns'][stage] for r in rows)/1e6:.3f}"
                for stage in ("source", "lower_verify", "object_emit", "link_publish")),
              status + ("-noisy" if mad > 10 else ""))


if __name__ == "__main__":
    if len(sys.argv) == 2:
        summarize(sys.argv[1])
    else:
        with tempfile.TemporaryDirectory(dir="target") as tmp:
            run(Path(tmp).resolve())

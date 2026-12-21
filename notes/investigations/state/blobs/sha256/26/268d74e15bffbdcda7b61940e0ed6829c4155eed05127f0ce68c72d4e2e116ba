"""Time fresh release CLI builds of edited scalar programs, including publication."""
import json
import os
from pathlib import Path
import shutil
import statistics
import subprocess as sp
import sys
import tempfile


def programs(k):
    yield "edit", f"x + {k}", [(1, 1+k), (-1, k-1)]
    yield "lazy", f"if x = 0 then {k} else quotient({k}, x)", [(0, k), (-1, -k)]
    yield "compose", f"(x + {k}) * (x - {k}) + x", [(x, x*x-k*k+x) for x in (-3, 7)]


def run(root):
    os.sched_setaffinity(0, {int(os.environ.get("TRIAL_CPU", "6"))})
    release = Path("target/release").resolve()
    builds = {"current": release}
    if "TRIAL_BASE" in os.environ:
        builds["baseline"] = Path(os.environ["TRIAL_BASE"]).resolve()
    for name, directory in builds.items():
        runtime = root / name
        runtime.mkdir()
        (root / f"{name}.json").write_bytes(sp.check_output([
            directory / "examples/native-runtime-distribution", runtime,
            "runtime/native_cpu/package_core_v1.c",
        ]))
    timer = root / "timer"
    sp.run(["cc", "-O2", "performance/backends/measure.c", "-o", timer], check=True)
    modes = [(name, backend, linker) for name in builds
             for backend in ("cranelift", "llvm") for linker in ("bfd", "mold")]
    tools = {}
    for linker in ("bfd", "mold"):
        directory = root / linker
        directory.mkdir()
        for tool in ("as", "nm", "readelf", "clang-23", "ld", "ld.bfd", "ld.mold"):
            (directory / tool).symlink_to(shutil.which(tool))
        for tool in ("cc", "nm", "readelf"):
            driver = directory / tool
            flags = f" -fuse-ld={linker}" if tool == "cc" else ""
            if os.environ.get("TRIAL_TRACE"):
                if driver.is_symlink():
                    driver.unlink()
                driver.write_text(f'#!/bin/sh\nexec "{timer}" /usr/bin/{tool}{flags} "$@" 2>>"$TRACE_LOG"\n')
            elif tool == "cc":
                driver.write_text(f'#!/bin/sh\nexec /usr/bin/cc{flags} "$@"\n')
            else:
                continue
            driver.chmod(0o755)
        tools[linker] = dict(os.environ, PATH=str(directory), CUDA_VISIBLE_DEVICES="")
    source = root / "main.tes"
    for i in range(12):
        for case, expr, vectors in programs(i+1):
            source.write_text(f"main(x) : Int → Int ← {expr}\n")
            shift = i % len(modes)
            for name, backend, linker in modes[shift:] + modes[:shift]:
                runtime = root / name
                spec = root / f"{name}.json"
                release = builds[name]
                binary = root / f"{case}-{i}-{backend}-{linker}-{name}"
                cmd = [timer, release / "tessera", "build", source, "--backend", backend,
                       "--runtime-dir", runtime, "--runtime-requirement", spec,
                       "--build-timings", "-o", binary]
                trace = binary.with_suffix(".trace")
                p = sp.run(cmd, env=dict(tools[linker], TRACE_LOG=str(trace)), text=True, capture_output=True, timeout=60)
                if p.returncode:
                    raise RuntimeError(p.stderr)
                log, stats = p.stderr.rsplit("\nMEASURE ", 1)
                wall, rss = map(int, stats.split())
                report = json.loads(log)
                if len(builds) > 1:
                    report["compiler"] = name
                if trace.exists():
                    report["subprocess_ns"] = [int(line.split()[1]) for line in trace.read_text().splitlines()
                                               if line.startswith("MEASURE ")]
                comments = sp.check_output(["readelf", "-p", ".comment", binary])
                if (b"mold " in comments) != (linker == "mold"):
                    raise RuntimeError(comments)
                for x, expected in vectors:
                    value = sp.check_output([binary], input=str(x), text=True, env=tools[linker])
                    if value.strip() != f"⟨result: {expected}⟩":
                        raise ValueError((case, x, value, expected))
                print(json.dumps(dict(report, case=case, sample=i, linker=linker,
                                      wall_ns=wall, rss_kib=rss, size=binary.stat().st_size)),
                      flush=True)


def trace_summary(path):
    rows = [json.loads(line) for line in Path(path).read_text().splitlines()]
    print("ld samples assembly_ms target_ms emitter_nm_ms launcher_nm_ms metadata_nm_ms core_nm_ms link_ms readelf_ms total_nm_ms")
    for linker in ("bfd", "mold"):
        values = [r["subprocess_ns"] for r in rows
                  if r["backend"] == "cranelift" and r["sample"] and r["linker"] == linker]
        if len(values) != 33 or any(len(v) != 8 for v in values):
            raise ValueError("unexpected process count")
        print(linker, len(values), *(f"{statistics.median(v)/1e6:.3f}" for v in zip(*values)),
              f"{statistics.median(sum(v[2:6]) for v in values)/1e6:.3f}")


def compare(path):
    groups = {}
    for line in Path(path).read_text().splitlines():
        row = json.loads(line)
        key = row["case"], row["backend"], row["linker"]
        pair = groups.setdefault(key, {}).setdefault(row["compiler"], {})
        if row["sample"] in pair:
            raise ValueError("duplicate row")
        pair[row["sample"]] = row
    if len(groups) != 12:
        raise ValueError("missing cells")
    print("case backend ld version first_ms median_ms p95_ms mad_pct link_ms peak_kib bytes wins")
    for key, versions in sorted(groups.items()):
        for version in ("baseline", "current"):
            rows = versions[version]
            if set(rows) != set(range(12)):
                raise ValueError("missing samples")
            samples = [rows[i] for i in range(1, 12)]
            wall = [r["wall_ns"] for r in samples]
            med = statistics.median(wall)
            mad = statistics.median(abs(t-med) for t in wall)
            link = statistics.median(r["stages_ns"]["link_publish"] for r in samples)
            wins = sum(t < versions["baseline"][i]["wall_ns"] for i, t in enumerate(wall, 1))
            print(*key, version, *(f"{ns/1e6:.3f}" for ns in (rows[0]["wall_ns"], med, max(wall))),
                  f"{100*mad/med:.2f}", f"{link/1e6:.3f}", max(r["rss_kib"] for r in samples),
                  statistics.median(r["size"] for r in samples), wins if version == "current" else "-")


def summarize(path):
    groups = {}
    for line in Path(path).read_text().splitlines():
        row = json.loads(line)
        group = groups.setdefault((row["case"], row["backend"], row["linker"]), {})
        i = row["sample"]
        if i in group:
            raise ValueError("duplicate measurement")
        group[i] = row
    if len(groups) != 12 or any(set(g) != set(range(12)) for g in groups.values()):
        raise ValueError("incomplete measurements")
    print("case backend ld first_ms median_ms p95_ms mad_pct peak_kib bytes validate_ms emit_ms asm_ms link_ms wins_vs_bfd")
    for (case, backend, linker), rows in sorted(groups.items()):
        samples = [rows[i] for i in range(1, 12)]
        wall = [r["wall_ns"] for r in samples]
        med = statistics.median(wall)
        mad = statistics.median(abs(t-med) for t in wall)
        base = groups[case, backend, "bfd"]
        wins = sum(t < base[i]["wall_ns"] for i, t in enumerate(wall, 1))
        print(case, backend, linker,
              *(f"{ns/1e6:.3f}" for ns in (rows[0]["wall_ns"], med, max(wall))),
              f"{100*mad/med:.2f}", max(r["rss_kib"] for r in samples),
              statistics.median(r["size"] for r in samples),
              *(f"{statistics.median(r['stages_ns'][stage] for r in samples)/1e6:.3f}"
                for stage in ("runtime_validate", "object_emit", "metadata_assemble", "link_publish")),
              wins if linker != "bfd" else "-")


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--trace":
        trace_summary(sys.argv[2])
    elif len(sys.argv) == 3 and sys.argv[1] == "--compare":
        compare(sys.argv[2])
    elif len(sys.argv) == 2:
        summarize(sys.argv[1])
    else:
        with tempfile.TemporaryDirectory(dir="target") as scratch:
            run(Path(scratch).resolve())

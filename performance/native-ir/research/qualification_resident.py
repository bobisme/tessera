"""Resident kernels from the release CLI, excluding parsing and formatting."""
import json
import os
from pathlib import Path
import shutil
from statistics import median
import subprocess as sp
import sys
import tempfile

from qualification import MODES, SOURCES, TESS, payload, result, stock_args, workloads
from resident import HERE, instrument, timed


def package(root):
    src = root / "runtime/native_cpu"
    shutil.copytree("runtime/native_cpu", src, ignore=shutil.ignore_patterns("target"))
    (root / "src").symlink_to(Path("src").resolve())
    arrays = src / "launcher_arrays.rs"
    text = arrays.read_text()
    begin = text.index("    let admit = |index:")
    end = text.index("    let result = roots\n", begin)
    render = text.index("    let mut rendered =", end)
    stats = text.index('    if std::env::var_os("TESSERA_NATIVE_REUSE_STATS")', render)
    finish = text.index("    Ok(rendered)", stats)
    body = "let inputs = opaque(&inputs);\n" + text[begin:end]
    output = "roots[slots[program.result]].take().expect(\"verified result\")"
    arrays.write_text(text[:begin] + "let result = " + timed(body, output) + ";\n"
                      + text[render:stats] + text[finish:])
    scalar = src / "launcher_v1.rs"
    text = scalar.read_text()
    begin = text.index("    let status =\n        unsafe { tessera_launcher_entry_v1")
    end = text.index("    let snapshot_result =", begin)
    body = "let input = opaque(input);\n" + text[begin:end]
    scalar.write_text(text[:begin] + "let status = " + timed(body, "status") + ";\n" + text[end:])
    runtime = root / "package"
    runtime.mkdir()
    spec = root / "requirement.json"
    spec.write_bytes(sp.check_output([TESS.parent / "examples/native-runtime-distribution",
                                     runtime, src / "package_core_v1.c"]))
    return ["--runtime-dir", runtime, "--runtime-requirement", spec]


def run(root):
    os.environ.pop("TESSERA_NATIVE_REUSE", None)
    os.environ.pop("TESSERA_NATIVE_REUSE_STATS", None)
    flags = package(root)
    rustc = sp.check_output(["rustup", "which", "rustc"], text=True).strip()
    os.sched_setaffinity(0, {6})
    for tag, name, dims, xs, expected in workloads():
        stock = root / f"{name}-rust"
        if not stock.exists():
            rs = root / f"{name}.rs"
            env = dict(os.environ, PATH=f"{HERE}/capture:" + os.environ["PATH"],
                       REAL_RUSTC=rustc, CAPTURE_RS=str(rs))
            sp.run([TESS, "build", "--backend", "rust", SOURCES[name], "-o", root / name],
                   env=env, check=True, stdout=sp.DEVNULL)
            rs.write_text(instrument(rs.read_text(), name))
            sp.run([rustc, "--edition", "2024", "-O", "-Ctarget-cpu=native", rs,
                    "-o", stock], check=True)
            for b in MODES[1:]:
                sp.run([TESS, "build", SOURCES[name], "--backend", b, *flags,
                        "-o", root / f"{name}-{b}"], check=True, stdout=sp.DEVNULL)
        raw = payload(xs)
        for i in range(12):
            shift = i % len(MODES)
            for b in MODES[shift:] + MODES[:shift]:
                p = sp.run([root / f"{name}-{b}", *stock_args(name, dims)], input=raw,
                           capture_output=True, check=True, timeout=30)
                if result(0, p.stdout.decode().strip(), "") != expected:
                    raise ValueError((name, tag, b, p.stdout[:100]))
                ns = list(map(float, p.stderr.split()))
                if len(ns) != (2 if b == "rust" else 1):
                    raise ValueError(ns)
                print(json.dumps(dict(tag=tag, name=name, backend=b, sample=i, ns=ns[0])),
                      flush=True)


def summarize(path):
    groups = {}
    for line in Path(path).read_text().splitlines():
        r = json.loads(line)
        rows = groups.setdefault((r["name"], r["tag"], r["backend"]), {})
        if r["sample"] in rows:
            raise ValueError("duplicate")
        rows[r["sample"]] = r["ns"]
    print("name tag backend median_ns p95_ns mad_pct ratio wins")
    for tag, name, *_ in workloads():
        for b in MODES:
            rows = groups.pop((name, tag, b))
            if set(rows) != set(range(12)):
                raise ValueError("incomplete")
            xs = [rows[i] for i in range(1,12)]
            if b == "rust":
                base = xs
            med = median(xs)
            print(name, tag, b, f"{med:.3f}", f"{max(xs):.3f}",
                  f"{100*median(abs(x-med) for x in xs)/med:.2f}",
                  f"{med/median(base):.3f}", sum(x < y for x,y in zip(xs,base)))
    if groups:
        raise ValueError("unexpected groups")


if __name__ == "__main__":
    if len(sys.argv) == 2:
        summarize(sys.argv[1])
    else:
        with tempfile.TemporaryDirectory(dir="target") as tmp:
            run(Path(tmp).resolve())

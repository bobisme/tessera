#!/usr/bin/env python3
"""Report which example programs each CPU backend builds, and why others refuse.

Run from the repository root after building the CLI and the runtime stager:

    cargo build --features native-cranelift --bin tessera \\
        --example native-runtime-distribution
    python3 -B performance/native-ir/survey.py

Every example under `examples/` is built, not run. Pass paths to check only
those. A native build also tries the opt-in effect and task profiles.
"""

import argparse
import collections
import concurrent.futures
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
NATIVE = ("cranelift", "llvm")
PROFILES = ("--native-effects", "--native-tasks")


def build(cli, runtime, source, backend, output, *flags):
    """Return `None` for a successful build, else its refusal."""
    command = [cli, "build", source, "--backend", backend, "-o", output, "--json", *flags]
    if backend != "rust":
        command += ["--runtime-dir", runtime, "--runtime-requirement", f"{runtime}.json"]
    try:
        proc = subprocess.run(command, cwd=ROOT, capture_output=True, text=True, timeout=300)
    except subprocess.TimeoutExpired:
        return {"class": "timeout"}
    if proc.returncode == 0:
        return None
    try:
        return json.loads(proc.stderr)
    except json.JSONDecodeError:
        return {"class": "unknown", "message": proc.stderr[-200:]}


def survey(cli, runtime, source, scratch, backends):
    """Map each backend to `ok`, `ok FLAG` or a refusal."""
    row = {}
    for backend in backends:
        output = scratch / f"{source.replace('/', '-')}-{backend}"
        refusal = build(cli, runtime, source, backend, output)
        row[backend] = refusal or "ok"
        if refusal and backend != "rust":
            for flag in PROFILES:
                other = build(cli, runtime, source, backend, output, flag)
                if other is None:
                    row[backend] = f"ok {flag}"
                    break
                # The effect profile names the real obstacle of an effect program.
                if flag == PROFILES[0] and "effect" in refusal.get("message", ""):
                    row[backend] = other
        output.unlink(missing_ok=True)
    return row


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("sources", nargs="*", help="examples to check (default: all)")
    parser.add_argument("--cli", type=Path)
    parser.add_argument("--distribution", type=Path)
    parser.add_argument("--jobs", type=int, default=6)
    parser.add_argument("--native-only", action="store_true",
                        help="skip the slow Rust builds; also lists programs that Rust refuses")
    parser.add_argument("--json", action="store_true", help="print one object per example")
    args = parser.parse_args()
    backends = NATIVE if args.native_only else ("rust", *NATIVE)
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve() / "debug"
    cli = (args.cli or target / "tessera").resolve()
    distribution = (args.distribution or target / "examples/native-runtime-distribution").resolve()
    sources = args.sources or sorted(
        str(path.relative_to(ROOT)) for path in (ROOT / "examples").rglob("*.tes"))
    with tempfile.TemporaryDirectory(prefix="tessera-survey-") as scratch:
        scratch = Path(scratch)
        runtime = scratch / "runtime"
        runtime.mkdir()
        requirement = subprocess.run(
            [distribution, runtime, "runtime/native_cpu/package_core_v1.c"],
            cwd=ROOT, check=True, capture_output=True, text=True).stdout
        Path(f"{runtime}.json").write_text(requirement)
        with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
            rows = list(pool.map(
                lambda source: survey(cli, runtime, source, scratch, backends), sources))
    if args.json:
        for source, row in zip(sources, rows):
            print(json.dumps({"source": source, **row}, ensure_ascii=False))
        return
    built = {backend: sum(isinstance(row[backend], str) for row in rows)
             for backend in backends}
    print(f"{len(sources)} examples; built by", ", ".join(f"{b}: {n}" for b, n in built.items()))
    stock = [(source, row) for source, row in zip(sources, rows) if row.get("rust", "ok") == "ok"]
    reports = {}
    for backend in NATIVE:
        refused = collections.defaultdict(list)
        for source, row in stock:
            refusal = row[backend]
            if not isinstance(refusal, str):
                message = refusal.get("message", "").removeprefix(f"{source}: ")
                message = message.replace(f"{ROOT}/", "")
                refused[refusal.get("operation"), message].append(source)
        reports[backend] = refused
    same = len({json.dumps(sorted(r.values())) + str(sorted(map(str, r)))
                for r in reports.values()}) == 1
    for backend, refused in reports.items():
        if same and backend != NATIVE[0]:
            continue
        name = " and ".join(NATIVE) if same else backend
        scope = "" if args.native_only else " that Rust builds"
        print(f"\n{name}: refuse {sum(map(len, refused.values()))} of {len(stock)}{scope}")
        for (operation, message), names in sorted(refused.items(), key=lambda kv: -len(kv[1])):
            print(f"  {operation}: {message}")
            for name in names:
                print(f"    {name}")


if __name__ == "__main__":
    main()

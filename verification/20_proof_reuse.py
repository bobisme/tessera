"""Time generated local Lean obligations after Day 1 edits. See verification/README.md."""

import json
import os
import resource
import shutil
import statistics
import subprocess
import tempfile
import time
from collections import Counter
from itertools import product
from math import prod
from pathlib import Path

from lean_worker import Rejected, worker

ROOT = Path(__file__).resolve().parents[1]


def timed(command, cwd, *, reject=False):
    start = time.perf_counter_ns()
    result = subprocess.run(
        command, cwd=cwd, capture_output=True, text=True, check=False,
        env={**os.environ, "LEAN_PATH": str(cwd)},
    )
    elapsed = (time.perf_counter_ns() - start) / 1e6
    if reject:
        if result.returncode == 0 or "type mismatch" not in (result.stdout + result.stderr).lower():
            raise RuntimeError(f"expected Lean type mismatch: {result}")
    else:
        if result.returncode:
            raise RuntimeError(result.stdout + result.stderr)
    return result.stdout, elapsed


def witness():
    """Search small concrete Day 1 inputs for a changed top-three product."""
    for size in range(4, 7):
        for xs in product((2, 3, 5, 7), repeat=size):
            counts = Counter(xs)
            if len(counts) < 3:
                continue
            original = sorted(counts, key=counts.get, reverse=True)[:3]
            changed = sorted(counts, key=counts.get)[:3]
            if prod(original) != prod(changed):
                return xs, list(counts.items()), original, changed
    raise RuntimeError("no distinguishing input found")


def expect_rejection(check, source, reason):
    try:
        check(source)
    except Rejected as error:
        if reason.lower() not in str(error).lower():
            raise
    else:
        raise RuntimeError(f"expected Lean rejection: {source}")


def elapsed(start):
    return (time.perf_counter_ns() - start) / 1e6


def child_cpu():
    usage = resource.getrusage(resource.RUSAGE_CHILDREN)
    return (usage.ru_utime + usage.ru_stime) * 1000


def persistent(tmp, generated, wrong):
    def body(claims):
        return "open StableTop\n" + "\n\n".join(claims)

    cpu = child_cpu()
    start = time.perf_counter_ns()
    with worker(tmp) as check:
        startup = elapsed(start)
        times = []
        # Always check both claims. No cache, batching across edits or future input.
        for _ in range(10):
            for _, claims, _, _ in generated:
                start = time.perf_counter_ns()
                check(body(claims))
                times.append(elapsed(start))
        print(f"worker startup {startup:.1f} ms; first five {sum(times[:5]):.1f} ms; "
              f"50 requests median {statistics.median(times):.2f} ms, "
              f"p95 {statistics.quantiles(times, n=20, method='inclusive')[18]:.2f} ms")

        start = time.perf_counter_ns()
        expect_rejection(check, body([wrong]), "type mismatch")
        reject_ms = elapsed(start)
        xs, rows, reference, candidate = witness()
        found_ms = elapsed(start)
        # Specialize the exact rejected equation, then prove its negation.
        _, equation = wrong.split("example (rows : List Row) :", 1)
        lhs, rhs = equation.split(":=", 1)[0].split(" =")
        claim = (f"example : {lhs} ≠ {rhs} := by rw [← correct true]; decide"
                 .replace("rows", f"({rows} : List Row)"))
        check(body([claim]))
        print(f"rejected at {reject_ms:.2f} ms; witness at {found_ms:.2f} ms; "
              f"Lean confirmed inequality at {elapsed(start):.2f} ms")
        print(f"{xs}: {reference} → {candidate}, products {prod(reference)} → {prod(candidate)}")
        check(body(generated[0][1]))
        check("def transient := 42")
        expect_rejection(check, "#check transient", "unknown identifier")
        expect_rejection(check, "example : True := by sorry", "uses `sorry`")
        check(body(generated[0][1]))
        print("repair, request isolation and proof-hole controls passed")
    print(f"whole worker CPU including startup, 50 checks and controls: {child_cpu() - cpu:.1f} ms")


def trial(tmp):
    metadata = subprocess.check_output(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"], cwd=ROOT
    )
    exe = Path(json.loads(metadata)["target_directory"]) / "release" / "tessera"
    lean = ["lean", "-DwarningAsError=true"]
    shutil.copy(ROOT / "verification/StableTop.lean", tmp)
    source = (ROOT / "examples/day1.tes").read_text()
    glyphs = (ROOT / "examples/day1-glyph.tes").read_text()
    edits = [
        ("original", source, 2),
        ("glyphs", glyphs, 0),
        ("most five", source.replace("take 3", "take 5", 1), 1),
        ("both five", source.replace("take 3", "take 5"), 1),
        ("restore", source, 0),
    ]
    generated = []
    for label, text, expected in edits:
        (tmp / "Edit.tes").write_text(text)
        output, ms = timed([exe, "plan", "Edit.tes", "--lean"], tmp)
        header, *claims = output.strip().split("\n\n")
        if header != "import StableTop\nopen StableTop" or len(claims) != 2:
            raise RuntimeError(f"missing obligations for {label}: {output}")
        generated.append((label, claims, expected, ms))

    def check(claims, *, reject=False):
        (tmp / "Edit.lean").write_text(header + "\n\n" + "\n\n".join(claims) + "\n")
        return timed([*lean, "Edit.lean"], tmp, reject=reject)[1]

    _, build = timed([*lean, "-o", "StableTop.olean", "StableTop.lean"], tmp)
    print(f"build library: {build:.1f} ms; import alone: {check([]):.1f} ms")
    # Only successful checks enter this cache. Library, imports, checker and flags
    # are fixed for this temporary directory. Never persist these keys across builds.
    seen = set()
    fresh_times = []
    cache_times = []
    fresh_cpu = 0
    for label, claims, expected, ms in generated:
        cpu = child_cpu()
        fresh = check(claims)
        fresh_cpu += child_cpu() - cpu
        fresh_times.append(fresh)
        pending = [c for c in claims if c not in seen]
        if len(pending) != expected:
            raise RuntimeError(f"{label}: expected {expected} new claims, got {pending}")
        replay = check(pending) if pending else 0
        seen.update(pending)
        cache_times.append(replay)
        print(f"{label:10} plan {ms:5.2f} ms  replay {fresh:6.1f} ms  "
              f"new claims {len(pending)}  selective {replay:6.1f} ms")
    print(f"median plan {statistics.median(e[3] for e in generated):.2f} ms; "
          f"Lean totals: full {sum(fresh_times):.1f} ms, selective {sum(cache_times):.1f} ms, "
          f"one batch {check(sorted(seen)):.1f} ms")
    print(f"five fresh check processes CPU: {fresh_cpu:.1f} ms")
    original = generated[0][1][0]
    wrong = original.replace("bounded (rank true)", "bounded (rank false)")
    check([wrong], reject=True)
    print("negative control: opposite direction rejected")
    persistent(tmp, generated, wrong)


if __name__ == "__main__":
    subprocess.run(["cargo", "build", "--release", "--quiet"], cwd=ROOT, check=True)
    with tempfile.TemporaryDirectory() as directory:
        trial(Path(directory))

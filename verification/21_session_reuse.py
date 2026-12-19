"""Exercise the actual Tessera batch CLI, with one outstanding request at a time."""

import json
import re
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SUMMARY = re.compile(
    r"Claims: (\d+) retained, (\d+) restored, (\d+) checked, (\d+) inactive"
)


def request(process, path, source):
    path.write_text(source)
    start = time.perf_counter_ns()
    print(path, file=process.stdin, flush=True)
    lines = []
    for line in process.stdout:
        lines.append(line)
        if line.startswith("Status:"):
            break
    elapsed = (time.perf_counter_ns() - start) / 1e6
    report = "".join(lines)
    match = SUMMARY.search(report)
    if not match or not report.endswith("Status: requested checks passed\n"):
        raise RuntimeError(report)
    return tuple(map(int, match.groups())), elapsed


def replay(process, path):
    day = (ROOT / "examples/day1.tes").read_text()
    glyph = (ROOT / "examples/day1-glyph.tes").read_text()
    five = day.replace("take 3", "take 5", 1)
    visible = day.replace(
        "⟨ most:  counts → keysByCount(desc)",
        "r ← counts → keysByCount(desc)\n  ⟨ all: r ∥ most: r",
    )
    edits = [
        ("original", day, (0, 0, 2, 0)),
        ("glyphs", glyph, (2, 0, 0, 0)),
        ("change one k", five, (1, 0, 1, 1)),
        ("change both", five.replace("take 3", "take 5"), (1, 0, 1, 1)),
        ("restore", day, (0, 2, 0, 2)),
        ("expose rank", visible, (1, 0, 0, 1)),
        ("hide rank", day, (1, 1, 0, 0)),
        ("reverse input", day.replace("frequencies xs", "xs → reverse → frequencies"), (2, 0, 0, 0)),
    ]
    print("edit           retained restored checked inactive   round trip")
    for label, source, expected in edits:
        counts, elapsed = request(process, path, source)
        if counts != expected:
            raise RuntimeError((label, counts, expected))
        print(f"{label:14} " + "".join(f"{n:8}" for n in counts) + f" {elapsed:10.3f} ms")

    # Each cutoff is new on the first sweep. Replay identical files to isolate
    # receipt lookup from the cost of checking one fresh claim in a warm worker.
    sweep = [day.replace("take 3", f"take {k}", 1) for k in range(1, 17) if k not in (3, 5)]
    for label, expected in [("fresh", 1), ("reused", 0)]:
        times = []
        for text in sweep:
            counts, elapsed = request(process, path, text)
            if counts[2] != expected:
                raise RuntimeError((label, counts))
            times.append(elapsed)
        print(f"{label}: {len(times)} edits, median {statistics.median(times):.3f} ms, "
              f"range {min(times):.3f}–{max(times):.3f} ms")


def mixed(process, path, changes):
    source = (ROOT / "examples/prefixes.tes").read_text()
    counts, cold = request(process, path, source)
    if counts != (0, 0, 4, 0):
        raise RuntimeError(counts)
    print(f"mixed, {changes} cutoff(s) changing: first check {cold:.3f} ms")
    sweep = [source.replace("take 3", f"take {k}", changes) for k in range(1, 17) if k != 3]
    for label, expected in [
        ("fresh", (4 - changes, 0, changes, changes)),
        ("restore", (4 - changes, changes, 0, changes)),
    ]:
        times = []
        for edit in sweep:
            counts, elapsed = request(process, path, edit)
            if counts != expected:
                raise RuntimeError((label, counts, expected))
            times.append(elapsed)
        print(f"{label}: {len(times)} edits, median {statistics.median(times):.3f} ms, "
              f"range {min(times):.3f}–{max(times):.3f} ms")


def session(exe, experiment, *args):
    with tempfile.TemporaryDirectory() as tmp, subprocess.Popen(
        [exe, "check", "--batch", "--fresh", "--explain-reuse"],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
    ) as child:
        experiment(child, Path(tmp) / "edit.tes", *args)
        child.stdin.close()
        if child.wait():
            raise RuntimeError("batch check failed")


if __name__ == "__main__":
    subprocess.run(["cargo", "build", "--release", "-q"], cwd=ROOT, check=True)
    metadata = subprocess.check_output(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"], cwd=ROOT
    )
    exe = Path(json.loads(metadata)["target_directory"]) / "release" / "tessera"
    session(exe, replay)
    for changes in (1, 4):
        session(exe, mixed, changes)

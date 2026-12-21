"""Summarize complete release grids. A clean timing result cannot approve rollout."""
import json
from math import ceil
from pathlib import Path
from statistics import median
import sys

from qualification import MODES, workloads


def evaluate(path):
    groups = {}
    for line in Path(path).read_text().splitlines():
        row = json.loads(line)
        key = row["name"], row["tag"], row["backend"]
        samples = groups.setdefault(key, {})
        i = row["sample"]
        if i in samples or row["ns"] <= 0:
            raise ValueError((key, i))
        samples[i] = row["ns"]
    cases = [(name, tag) for tag, name, *_ in workloads()] + [("edit", "edit")]
    names = list(dict.fromkeys(name for name, _ in cases))
    expected = {(name, tag, backend) for name, tag in
                cases + [(name, "build") for name in names] for backend in MODES}
    if expected != groups.keys() or any(set(s) != set(range(12)) for s in groups.values()):
        raise ValueError("incomplete or unexpected grid")

    def times(name, tag, backend):
        return [groups[name, tag, backend][i] for i in range(1, 12)]

    def noisy(xs):
        center = median(xs)
        return median(abs(x - center) for x in xs) > center / 10

    print("Cranelift build p95 (ms), excluding edit")
    for name in names:
        if name != "edit":
            xs = times(name, "build", "cranelift")
            status = "miss" if max(xs) >= 50_000_000 else "pass"
            print(name, f"{max(xs)/1e6:.6f}", status, "high-MAD" if noisy(xs) else "stable-MAD")
    print("Median edited build + run (ms)")
    for backend in MODES:
        paired = zip(times("edit", "build", backend), times("edit", "edit", backend))
        print(backend, f"{median(a+b for a,b in paired)/1e6:.6f}")
    print("Process regressions >10%: name set backend ratio slower_pairs confidence "
          "runs_to_recover_rust_build")
    for name, tag in cases:
        baseline = times(name, tag, "rust")
        for backend in MODES[1:]:
            xs = times(name, tag, backend)
            penalty = median(xs) - median(baseline)
            if penalty * 10 <= median(baseline):
                continue
            saving = median(times(name, "build", "rust")) - median(times(name, "build", backend))
            slower = sum(a > b for a, b in zip(xs, baseline))
            uncertain = noisy(xs) or noisy(baseline) or slower < 9
            print(name, tag, backend, f"{median(xs)/median(baseline):.4f}", slower,
                  "uncertain" if uncertain else "consistent", max(0, ceil(saving / penalty)))


if __name__ == "__main__":
    for path in sys.argv[1:]:
        print(Path(path).name)
        evaluate(path)

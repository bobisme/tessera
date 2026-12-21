"""Print paired admission medians from the ten retained test outputs."""
from pathlib import Path
from statistics import median

root = Path(__file__).parent
data = {}
for version in ("before", "after"):
    for suffix in ("", "2", "3", "4", "5"):
        text = (root / f"{version}{suffix}.txt").read_text()
        assert "1 passed; 0 failed" in text
        for line in text.splitlines():
            if line.startswith(("tiny", "gather", "logs", "fields")):
                name, size, phase, t = line.split()
                data.setdefault((name, size, phase), {}).setdefault(version, []).append(int(t))

assert len(data) == 20
print("case", "json_bytes", "phase", "before_ns", "after_ns", "before/after", "faster_pairs", sep="\t")
for key, series in data.items():
    old, new = series["before"], series["after"]
    assert len(old) == len(new) == 5
    a, b = median(old), median(new)
    print(*key, a, b, round(a / b, 3), sum(x > y for x, y in zip(old, new)), sep="\t")

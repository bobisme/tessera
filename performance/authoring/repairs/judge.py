"""Frozen task specifications, independent oracles, and scripted edits."""

from collections import Counter
import math
from pathlib import Path
import random
import re
import shutil
import struct

FIXTURES = Path(__file__).resolve().parent / "fixtures"
LIB = "readings/src/lib.tes"
MAIN = "report/src/main.tes"
TASKS = {
    "shape": "Return exactly the three smallest readings in ascending order, including duplicates. "
             "Keep the application unchanged and reject fewer than three readings.",
    "contract": "Make the application verify a four-reading minimum at its own boundary. "
                "Keep the library and its promised sorted four-smallest result unchanged.",
    "sharing": "Keep both outputs unchanged while computing the ascending sort only once. "
               "The high branch must consume that shared sort, then keep positives and reverse them.",
    "numerical": "Keep ordered F32 arithmetic and compute half units per reading before summing. "
                 "Avoid overflowing on an unscaled intermediate sum; still reject a true ordered "
                 "overflow after scaling. Keep the application and exported type unchanged.",
    "multi": "Change both strict quotas from three to two, keeping the low and high orders and "
             "the size field. Fewer than two readings must still fail at the low branch first.",
}
EDITS = {
    "shape": {LIB: (("Vec Int 2", "Vec Int 3"), ("take 2", "take 3"))},
    "contract": {MAIN: (("  spec\n", "  spec\n    requires n ≥ 4\n"),)},
    "sharing": {LIB: (("xs → positive → sort", "low → positive"),)},
    "numerical": {LIB: (("(sum xs) × 0.5", "sum (xs × 0.5)"),)},
    "multi": {LIB: (("take 3", "take 2"),), MAIN: (("take 3", "take 2"),)},
}
PUBLIC = {
    "shape": [4, 2, -1, 4, 3, 1],
    "contract": [4, 2, -1, 4, 3, 1],
    "sharing": [4, 2, -1, 4, 3, 1],
    "numerical": [3e38, 3e38, -3e38],
    "multi": [4, 2, -1, 4, 3, 1],
}


def fixture(task, directory):
    for tree in ("common", task):
        shutil.copytree(FIXTURES / tree, directory, dirs_exist_ok=True)
    return {
        str(path.relative_to(directory)): path.read_text(encoding="utf-8")
        for path in sorted(directory.rglob("*")) if path.is_file()
    }


def scripted_edits(task, original):
    edits = {}
    for path, replacements in EDITS[task].items():
        text = original[path]
        for before, after in replacements:
            if text.count(before) != 1:
                raise RuntimeError(f"{task}: stale control for {path}: {before!r}")
            text = text.replace(before, after, 1)
        edits[path] = text
    return edits


def cases(task, seed):
    yield PUBLIC[task]
    yield from ([], [3], [3, -1], [8, 2, 2], [0, 0, 0, 0], [-3, -1, -1, -2])
    if task == "numerical":
        yield from ([3e38] * 3, [-3e38] * 3, [1e20, -1e20, 1], [1e20, 1, -1e20],
                    [3e38, -3e38, 3e38], [3e38, 3e38, 3e38, -3e38])
    else:
        yield [1, -(2**63), 2**63 - 1, 1]
    rng = random.Random(seed)
    for _ in range(16):
        n = rng.randrange(1, 16)
        if task == "numerical":
            yield [rng.randrange(-100, 100) * 0.125 for _ in range(n)]
        else:
            yield [rng.randrange(-10, 11) for _ in range(n)]


def f32(value):
    try:
        return struct.unpack("=f", struct.pack("=f", value))[0]
    except OverflowError:
        return math.copysign(math.inf, value)


def oracle(task, values):
    if task == "numerical":
        total = 0.0
        for index, value in enumerate(values):
            total = f32(total + f32(f32(value) * 0.5))
            if not math.isfinite(total):
                return {"class": "arithmetic", "operation": "sum", "file": LIB,
                        "reason": f"sum overflow at logical index {index}"}
        return [("result", total)]
    ordered = sorted(values)
    if task == "sharing":
        return [("low", ordered), ("high", [value for value in reversed(ordered) if value > 0])]
    quota = {"shape": 3, "contract": 4, "multi": 2}[task]
    if len(values) < quota:
        if task == "multi":
            return {"class": "bounds", "operation": "take", "file": MAIN,
                    "counts": {"observed": len(values), "permitted": quota, "unit": "elements"}}
        return {"class": "precondition", "operation": "requires", "file": MAIN,
                "reason": f"requires input length ≥ {quota} failed",
                "counts": {"observed": len(values), "permitted": quota, "unit": "elements"}}
    if task == "multi":
        return [("low", ordered[:quota]), ("high", list(reversed(ordered[-quota:]))),
                ("size", len(values))]
    return [("result", ordered[:quota])]


def agrees(reply, expected, numerical=False):
    if isinstance(expected, dict):
        error = reply.get("error", {})
        site = error.get("declaration") or {}
        return all(error.get(key) == value for key, value in expected.items()
                   if key not in ("file", "reason")) and (
            site.get("file") == expected["file"]
            and expected.get("reason", "") in error.get("message", "")
        )
    if "error" in reply:
        return False
    text = reply["output"].splitlines()[-1:]
    if numerical:
        match = re.fullmatch(r"⟨result: ([^⟩]+)⟩", text[0]) if text else None
        if not match:
            return False
        try:
            actual = float(match[1])
        except ValueError:
            return False
        # The interpreter prints decimal text. Compare its round trip in F32.
        return f32(actual) == expected[0][1]
    rendered = ", ".join(f"{field}: {value}" for field, value in expected)
    return text == [f"⟨{rendered}⟩"]


def shared_sort(trace):
    # Inspect the executed graph; one sort feeding Positive feeding Reverse.
    sorts = re.findall(r"^%(\d+) = Sort %0 :", trace, re.MULTILINE)
    if len(sorts) != 1:
        return False
    sorted_slot = sorts[0]
    path = re.search(rf"^%(\d+) = Positive %{sorted_slot} :", trace, re.MULTILINE)
    return bool(path and re.search(rf"^%\d+ = Reverse %{path[1]} :", trace, re.MULTILINE))


def grade(task, seed, cli, files):
    inputs = list(cases(task, seed))
    outputs = [agrees(cli("run", values), oracle(task, values), task == "numerical")
               for values in inputs]
    failures = Counter()
    if not all(outputs):
        failures["behavior"] = outputs.count(False)
    if "error" in cli("check"):
        failures["check"] = 1
    if task == "sharing" and not shared_sort(cli("inspect", PUBLIC[task]).get("output", "")):
        failures["sharing"] = 1
    if task == "numerical" and not re.search(
        r"^pub halfUnits\(\w+\)\s*:\s*Vec F32 \w+\s*→\s*F32\b", files[LIB], re.MULTILINE
    ):
        failures["exportType"] = 1
    library_checks = 0
    if task == "multi":
        for values in inputs:
            expected = (
                [("result", sorted(values, reverse=True)[:2])] if len(values) >= 2 else
                {"class": "bounds", "operation": "take", "file": LIB,
                 "counts": {"observed": len(values), "permitted": 2, "unit": "elements"}}
            )
            library_checks += 1
            if not agrees(cli("run", values, target=(LIB, "--only", "crest")), expected):
                failures["libraryBehavior"] += 1
    return {"passed": not failures, "cases": len(outputs), "libraryCases": library_checks,
            "failures": dict(failures)}

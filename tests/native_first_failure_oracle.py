#!/usr/bin/env python3
"""Replay a small strict first-failure corpus; emit raw observations as JSON.

Build both debug binaries first. This is separate from the trial's checker.
Unavailable metadata is explicit, never a wildcard in a parity assertion.
"""
import json
import re
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TESS = ROOT / "target/debug/tessera"
TRIAL = ROOT / "performance/native-ir/target/debug/native-ir"
# An I64, which stops beyond 64 bits in every engine. An Int goes on in `run`.
SOURCE = "tests/fixtures/backends/sum-word.tes"
INDEX = re.compile(r"logical index (\d+)")


def invoke(command, data=""):
    p = subprocess.run([str(c) for c in command], cwd=ROOT, input=data,
                       text=True, capture_output=True, timeout=120)
    return {"status": p.returncode, "stdout": p.stdout, "stderr": p.stderr}


def stock_fields(raw):
    if raw["status"] == 0:
        return {"status": 0, "stdout": raw["stdout"]}
    failure = json.loads(raw["stderr"])
    found = INDEX.search(failure["message"])
    # Message text is retained in raw observations: known line-number
    # differences must not hide disagreements in other structured fields.
    fields = {key: value for key, value in failure.items() if key != "message"}
    return {"status": raw["status"], "stdout": raw["stdout"],
            "index": int(found[1]) if found else None, **fields}


def assert_identical(expected, actual):
    """Compare all supplied fields; absent metadata is not silently accepted."""
    if expected != actual:
        raise AssertionError((expected, actual))


def mutation_checks():
    expected = {"index": 1, "stdout": "", "effects": ["committed"]}
    for mutation in ({"index": 2, "stdout": "", "effects": ["committed"]},
                     {"index": 1, "stdout": "", "effects": ["premature", "committed"]}):
        try:
            assert_identical(expected, mutation)
        except AssertionError:
            continue
        raise AssertionError("mutation was not detected")


def effect_cases(temp):
    source = "tests/fixtures/first-failure-order.tes"
    observations = []
    rejection = {}
    for backend in ("clif", "llvm"):
        output = temp / ("effect-trial-" + backend)
        rejection[backend] = invoke([TRIAL, backend, source, output])
        if rejection[backend]["status"] != 1 or output.exists():
            raise AssertionError((backend, "trial effect build changed", rejection[backend]))
    for entry in ("bindings", "arguments", "pipeline", "fields"):
        stock = temp / ("effect-" + entry)
        build = invoke([TESS, "build", "--backend", "rust", source, "--only", entry,
                        "--require-first-failure", "-o", stock, "--json"])
        if build["status"]:
            raise RuntimeError((entry, build))
        for value, operation, declaration_line in (
                ("9223372036854775807", "add", 3), ("1", "quotient", 4)):
            raw = {
                "interpreter": invoke([TESS, "run", source, "--only", entry,
                                       "--stdout", "--json"], value),
                "production": invoke([stock, "--stdout", "--json"], value),
            }
            expected = stock_fields(raw["interpreter"])
            actual = stock_fields(raw["production"])
            assert_identical(expected, actual)
            assert expected["status"] == 1 and expected["stdout"] == "committed\n", expected
            assert expected["class"] == "arithmetic" and expected["operation"] == operation, expected
            assert expected["declaration"]["line"] == declaration_line, expected
            assert expected["call"]["line"] in (13, 14, 19, 24, 29), expected
            # Mutate real observed outcomes, including the visible effect stream.
            for mutation in ({**actual, "stdout": "committed\nlater\n"},
                             {**actual, "declaration": {**actual["declaration"],
                                                        "line": declaration_line + 1}}):
                try:
                    assert_identical(expected, mutation)
                except AssertionError:
                    pass
                else:
                    raise AssertionError("real-outcome mutation was not detected")
            observations.append({"entry": entry, "input": value, "raw": raw,
                                 "structured": expected})
    return {"cases": observations, "trial_build": rejection,
            "trial_cells": {"clif": "unsupported: effect fixture fails to lower",
                            "llvm": "unsupported: effect fixture fails to lower"},
            "followup": "bn-ify7"}


def main():
    if not __debug__:
        raise SystemExit("assertions required")
    mutation_checks()
    cases = [
        ("success", SOURCE, "n=3", "1 2 3", "success"),
        ("empty", SOURCE, "n=0", "", "success"),
        ("overflow", SOURCE, "n=3", "9223372036854775807 1 -1", "overflow"),
        ("malformed", SOURCE, "n=3", "1 2", "malformed"),
        ("fused", "tests/fixtures/backends/fused-word.tes", "n=3",
         "0 9223372036854775807 -9223372036854775808", "overflow"),
        ("nonfinite", "tests/fixtures/backends/f64.tes", "n=3",
         "1e308 1e308 1e308", "overflow"),
        ("untaken-trap", "performance/native-ir/fixtures/branch.tes", "",
         "0 9223372036854775807", "success"),
    ]
    observations = []
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as temp:
        temp = Path(temp)
        for name, source, dims, data, category in cases:
            stock = temp / ("stock-" + name)
            build = invoke([TESS, "build", "--backend", "rust", source, "--require-first-failure", "-o", stock])
            if build["status"]:
                raise RuntimeError((name, build))
            prefix = temp / name
            built = invoke([TRIAL, "both", source, prefix] + ([dims] if dims else []))
            if built["status"]:
                raise RuntimeError((name, built))
            flags = ["--dims", dims] if dims else []
            raw = {
                "interpreter": invoke([TESS, "run", source, "-", *flags, "--json"], data),
                "production": invoke([stock, *flags, "--json"], data),
                "clif": invoke([str(prefix) + ".clif"], data),
                "llvm": invoke([str(prefix) + ".llvm"], data),
            }
            left, right = (stock_fields(raw[x]) for x in ("interpreter", "production"))
            assert_identical(left, right)
            for backend in ("clif", "llvm"):
                result = raw[backend]
                if category == "success":
                    assert_identical((0, raw["interpreter"]["stdout"]),
                                     (result["status"], result["stdout"]))
                elif category == "overflow":
                    match = INDEX.search(result["stderr"])
                    expected = (1, "", left["index"])
                    measured = (result["status"], result["stdout"],
                                int(match[1]) if match else None)
                    assert_identical(expected, measured)
                    try:
                        assert_identical(expected, (measured[0], measured[1], measured[2] + 1))
                    except AssertionError:
                        pass
                    else:
                        raise AssertionError("wrong index mutation was not detected")
                else:
                    # Different input grammar/protocol: record but don't assert parity.
                    assert_identical((2, ""), (result["status"], result["stdout"]))
            observations.append({"case": name, "source": source, "dims": dims, "input": data,
                                 "raw": raw, "stock_fields": left,
                                 "trial_comparison": (
                                     "status and visible output" if category == "success" else
                                     "status, visible output and logical index only" if category == "overflow" else
                                     "rejection only; different input diagnostic protocol")})
        effects = effect_cases(temp)
    print(json.dumps({"schema": 1, "cases": observations,
                      "trial_unavailable": {
                          "structured class, operation, source span": "bn-2nf4",
                          "structured malformed-input diagnostics": "bn-1xnl",
                          "helper call and declaration spans": "bn-p9di",
                          "effect sequence": "bn-ify7"},
                      "effect_cases": effects,
                      "mutation_checks": ["wrong index", "premature effect", "helper span"]},
                     indent=2, ensure_ascii=False))


if __name__ == "__main__":
    main()

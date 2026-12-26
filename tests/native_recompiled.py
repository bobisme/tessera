#!/usr/bin/env python3
"""Run native programs on a runtime that is compiled with much more inlining.

The results must not change. If they do, the unsafe code of the runtime has
undefined behaviour, which the usual build happens to hide. bn-3dwaa was such a
defect: texts in map keys were read through a null pointer.

Usage: native_recompiled.py [arguments for cargo test, such as --locked]
"""

import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parent.parent
# The first four are those that bn-3dwaa made fail, and their neighbours.
# Recursion has unsafe code that changes stacks, and regular expressions use it.
# The digits of F64 functions must not depend on how they are compiled.
TESTS = ("native_keys", "native_sorted", "native_maps", "native_recursive", "native_recursion",
         "native_regex", "native_f64")
MEANING = """
FAILED: the runtime gives other results when it is compiled differently.

This is undefined behaviour in runtime/native_cpu, unless the same tests fail
without this check too (cargo test {tests}).
The launchers were compiled with INLINED of runtime/native_cpu/build_launcher.rs.
Do not change that flag to make the check pass: another change of the code would
bring the defect back, without any message. bn-3dwaa is an example, and bn-1o3st
says how to search for the place."""


def main():
    tests = [part for name in TESTS for part in ("--test", name)]
    cargo = ["cargo", "test", *sys.argv[1:], *tests]
    # Without the variable first, so that a test which does not compile is not
    # reported as undefined behaviour.
    if subprocess.run([*cargo, "--no-run"], cwd=ROOT).returncode:
        return "the tests do not compile"
    built = ROOT / "target/test-launcher/inlined"
    env = dict(os.environ, TESSERA_TEST_INLINED_LAUNCHERS="1")
    failed = subprocess.run([*cargo, "--no-fail-fast"], cwd=ROOT, env=env).returncode
    if not built.is_dir():
        return f"the tests did not build other launchers in {built}"
    return MEANING.format(tests=" ".join(tests)) if failed else 0


if __name__ == "__main__":
    sys.exit(main())

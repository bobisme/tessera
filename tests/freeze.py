#!/usr/bin/env python3
"""Write every frozen outcome again: what programs give in `tessera run` and in
native builds. After a change that should change them, such as other names or
another way to print a value:

    python3 tests/freeze.py

Then read the diff, and say in the commit why it changes. This covers
native_cpu_frozen.json, of the rows of the backend gate, and the files beside
the programs in user-programs. Both have the same form: status, stdout and
stderr, the report of a failure with --json, and the files after the run if they
changed. An outcome on which the engines disagree is not written but named, and
the exit status is then 1.
"""
import argparse
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
FEATURES = ["--locked", "--no-default-features", "--features", "native-cranelift,native-images"]


def main():
    # No options. An unknown one, or --help, must not start to freeze.
    argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter).parse_args()
    build = ["cargo", "build", *FEATURES, "--bin", "tessera", "--example", "native-runtime-distribution"]
    if subprocess.run(build, cwd=ROOT).returncode:
        return 1
    programs = ["cargo", "test", *FEATURES, "--test", "user_programs"]
    failed = [
        subprocess.run([sys.executable, "-B", "tests/native_cpu_coverage.py", "--freeze"], cwd=ROOT),
        subprocess.run(programs, cwd=ROOT, env={**os.environ, "TESSERA_WRITE_USER_PROGRAMS": "1"}),
    ]
    subprocess.run(["git", "diff", "--stat", "--", "tests/native_cpu_frozen.json",
                    "tests/user-programs"], cwd=ROOT)
    return int(any(result.returncode for result in failed))


if __name__ == "__main__":
    sys.exit(main())

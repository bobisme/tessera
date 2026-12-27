#!/usr/bin/env python3
"""Count which groups of runtime functions the programs of this repository use.

Writes typical_programs.txt, from which build_pieces.rs takes the order of the
pieces in a launcher image. Do this when groups change and when many programs are
new. The order only saves space: programs work with any.

Usage: typical.py TESSERA RUNTIME_DIR REQUIREMENT [--check]
  They are a compiler and its runtime package (native-runtime-distribution).
  --check: only say what would change.

Every tracked .tes file is built. In the place of `cc` a script notes which
functions the objects of the program need, and links nothing.
"""
import collections
import concurrent.futures
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
OUT = HERE / "typical_programs.txt"
HEAD = """\
# Which groups of build_pieces.rs the programs of this repository use together, and
# how many programs do. Made by typical.py, which counted {count} programs.
# For a new group, add a line `1 GROUP, GROUP, ...` with those of a program that
# uses it, or count again. A line with 0 programs does not decide the order.
"""
# How a program can be built, from the least that it may do.
FLAGS = ([], ["--native-effects"], ["--native-tasks"])
# A program with one of these has another launcher than one without.
LAUNCHERS = {"provider-launcher-v1.o": "effects", "network-launcher-v1.o": "effects",
             "regex-launcher-v1.o": "regular expressions"}


def groups():
    source = (HERE / "build_pieces.rs").read_text()
    source = source[source.index("const GROUPS"):]
    source = source[:source.index("\n];\n")]
    found = re.findall(r'\(\s*"([^"]+)",\s*&\[(.*?)\]', source, re.S)
    return {name: re.findall(r'"([^"]+)"', functions) for name, functions in found}


def stand_in(directory):
    """A `cc` that lists what a program needs."""
    cc, nm = shutil.which("cc"), shutil.which("nm")
    script = directory / "cc"
    script.write_text(f"""#!/bin/bash
case " $* " in *kernel.o*) ;; *) exec {shlex.quote(cc)} "$@";; esac
for file in "$@"; do case "$file" in
  *launcher*.o) echo "launcher $(basename "$file")";;
  *kernel.o|*metadata.o) {shlex.quote(nm)} -u "$file" | sed 's/^ *U /needs /';;
esac; done >> "$TYPICAL_USES"
exit 1
""")
    script.chmod(0o755)


def uses(tessera, runtime, requirement, program, work):
    """The launcher of a program and the functions that it calls."""
    note = work / "uses"
    path = f"{work.parent}:{os.environ['PATH']}"
    env = dict(os.environ, PATH=path, TYPICAL_USES=str(note))
    for flags in FLAGS:
        command = [tessera, "build", ROOT / program, "-o", work / "program", "--backend", "cranelift",
                   "--linker", "system", *flags, "--runtime-dir", runtime, "--runtime-requirement", requirement]
        subprocess.run(command, cwd=work, env=env, capture_output=True, timeout=600)
        if note.exists():
            lines = [line.split() for line in note.read_text().splitlines()]
            launcher = next(name for kind, name in lines if kind == "launcher")
            return launcher, {name for kind, name in lines if kind == "needs"}
    return None


def count(arguments):
    of = {function: group for group, functions in groups().items() for function in functions}
    listed = subprocess.run(["git", "ls-files", "*.tes"], cwd=ROOT, check=True, capture_output=True, text=True)
    programs = listed.stdout.splitlines()
    sets = collections.Counter()
    with tempfile.TemporaryDirectory() as directory:
        directory = Path(directory)
        stand_in(directory)

        def one(item):
            index, program = item
            work = directory / str(index)
            work.mkdir()
            return uses(*arguments, program, work)

        with concurrent.futures.ThreadPoolExecutor(len(os.sched_getaffinity(0))) as pool:
            for found in pool.map(one, enumerate(programs)):
                if found is None:
                    continue  # Not a program, or not one for native builds.
                launcher, needed = found
                have = {of[name] for name in needed if name in of}
                if launcher in LAUNCHERS:
                    have.add(LAUNCHERS[launcher])
                sets[frozenset(have)] += 1
    return sets


def main():
    arguments = [Path(argument).resolve() for argument in sys.argv[1:] if argument != "--check"]
    if len(arguments) != 3:
        return __doc__
    order = list(groups())
    sets = count(arguments)
    total = sum(sets.values())
    if total < 100:
        return f"only {total} programs were built; is this package the one of this compiler?"
    lines = [(-programs, ", ".join(name for name in order if name in used)) for used, programs in sets.items() if used]
    lines = [f"{-programs} {names}" for programs, names in sorted(lines)]
    unused = [name for name in order if not any(name in used for used in sets)]
    if unused:
        lines.append(f"0 {', '.join(unused)}")
    text = HEAD.format(count=total) + "\n".join(lines) + "\n"
    print(f"{total} programs, {len(sets)} sets, {len(order)} groups; in no program: {', '.join(unused) or 'none'}")
    if "--check" in sys.argv:
        return None if OUT.exists() and OUT.read_text() == text else f"{OUT} would change"
    OUT.write_text(text)
    return None


if __name__ == "__main__":
    sys.exit(main())

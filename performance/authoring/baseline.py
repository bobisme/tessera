"""Replay three deterministic authoring workflows using the CPU CLI."""

import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
FIXTURES = Path(__file__).resolve().parent / "fixtures"
DIMS = "t=4,v=3,d=4,f=7"


class Replay:
    def __init__(self, binary, directory, verbose):
        self.binary = binary
        self.directory = directory
        self.verbose = verbose
        self.calls = 0
        self.replies = 0
        self.writes = 0

    def write(self, path, text):
        (self.directory / path).write_text(text, encoding="utf-8")
        self.writes += 1
        print(f"  write {path}")

    def call(self, *args, data=None, status=0, contains=()):
        self.calls += 1
        process = subprocess.run(
            [self.binary, *args], input=data, text=True, cwd=self.directory,
            capture_output=True, timeout=30, env={**os.environ, "TESSERA_WORKER": "local"},
        )
        self.replies += 1
        stdout = process.stdout.replace(str(self.directory), "<scratch>")
        stderr = process.stderr.replace(str(self.directory), "<scratch>")
        if process.returncode != status or any(s not in stdout + stderr for s in contains):
            raise RuntimeError((args, process.returncode, stdout, stderr))
        print(f"  {' '.join(args)} → exit {process.returncode}")
        if stderr:
            print("    " + stderr.strip().replace("\n", "\n    "))
        if self.verbose:
            print(stdout, end="")
        return stdout

    def totals(self, name):
        print(f"{name}: cli_calls={self.calls} replies={self.replies} "
              f"file_writes={self.writes}")


def statistics(r):
    source = (FIXTURES / "statistics.tes").read_text(encoding="utf-8")
    r.write("statistics.tes", source)
    r.call("run", "statistics.tes", data="1 2 3 4 5\n",
           contains=("⟨count: 5, total: 15, mean: 3, variance: 2⟩",))
    r.call("inspect", "statistics.tes", data="1 2 3 4 5\n", contains=("variance",))
    r.write("statistics.tes", source.replace("variance xs ⟩", "variances xs ⟩"))
    r.call("run", "statistics.tes", data="1 2 3 4 5\n", status=1,
           contains=("variances",))
    r.write("statistics.tes", source)
    r.call("run", "statistics.tes", data="5 3 5 3\n",
           contains=("⟨count: 4, total: 16, mean: 4, variance: 1⟩",))
    r.call("run", "statistics.tes", data="", status=1)


def checked_helper(r):
    # Copy a local dependency and only the consumer manifest/entry. Author the
    # new helper and explicitly wire it into the consumer; no registry needed.
    packages = ROOT / "examples/packages"
    shutil.copytree(packages / "stats", r.directory / "stats")
    (r.directory / "analysis/src").mkdir(parents=True)
    shutil.copyfile(packages / "analysis/tessera.toml", r.directory / "analysis/tessera.toml")
    shutil.copyfile(packages / "analysis/src/main.tes", r.directory / "analysis/src/main.tes")
    source = (FIXTURES / "selection.tes").read_text(encoding="utf-8")
    r.call("exports", "stats", contains=("ordered",))
    r.write("analysis/src/selection.tes", source)
    main = """use selection (smallest)

main(xs) : Vec Int n → Vec Int 4
  spec
    requires n ≥ 4
  ← smallest xs
"""
    r.write("analysis/src/main.tes", "use selection (smallest)\n\nmain(xs) ← smallest xs\n")
    r.call("check", "analysis", "--no-lean", status=1,
           contains=("cannot establish line 1: requires input length ≥ 4",))
    r.write("analysis/src/main.tes", main)
    r.call("check", "analysis", "--no-lean", contains=("Status: requested checks passed",))
    r.call("run", "analysis", data="4 1 2 9 1\n",
           contains=("⟨result: [1, 1, 2, 4]⟩",))
    r.call("inspect", "analysis", data="4 1 2 9 1\n", contains=("result",))
    r.write("analysis/src/selection.tes", source.replace("use stats (ordered)", "use stats (center)"))
    r.call("check", "analysis", "--no-lean", status=1, contains=("center",))
    r.write("analysis/src/selection.tes", source)
    r.call("run", "analysis", data="2 2 -1 0\n",
           contains=("⟨result: [-1, 0, 2, 2]⟩",))
    r.call("run", "analysis", data="2 1\n", status=1,
           contains=("requires input length ≥ 4 failed",))


def decoder_input(variant):
    # Same shape as tests/gpu.rs::decoder_inputs, with a second deterministic
    # weight vector. Neither case needs a GPU, training text or downloaded data.
    tokens = [0, 1, 2, 1, 1, 2, 1, 0]
    count = 3 * 4 + 4 * 4 + 8 * 4 * 16 + 2 * 4 * 7 + 4 * 3
    weights = [((i * 47 + i * i * 3 + variant * i) % 101) / 200 - 0.25
               for i in range(count)]
    return " ".join(map(str, tokens + weights))


def decoder(r):
    original = (ROOT / "examples/decoder.tes").read_text(encoding="utf-8")
    assert original.count("× 0.25)") == 2
    assert original.count("  p1 ←") == 1
    r.write("decoder.tes", original)
    r.call("run", "decoder.tes", "--dims", DIMS, data=decoder_input(0))
    r.call("inspect", "decoder.tes", "--dims", DIMS, data=decoder_input(0))
    literal = original.replace("× 0.25)", "× 0.125)")
    r.write("literal.tes", literal)
    edited = literal.replace("× 0.125)", "× headScale)").replace(
        "  p1 ←", "  headScale ← 0.125\n  p1 ←")
    r.write("decoder.tes", edited.replace("× headScale)", "× headScal)", 1))
    r.call("run", "decoder.tes", "--dims", DIMS, data=decoder_input(0), status=1,
           contains=("headScal",))
    r.write("decoder.tes", edited)
    for variant in (0, 1):
        data = decoder_input(variant)
        actual = r.call("run", "decoder.tes", "--dims", DIMS, data=data)
        expected = r.call("run", "literal.tes", "--dims", DIMS, data=data)
        if actual != expected:
            raise RuntimeError("shared scale changed the output of the literal edit")
        print(f"  gradient output {variant}: {hashlib.sha256(actual.encode()).hexdigest()}")
    # A silent one-head edit must not pass the two-head check.
    r.write("decoder.tes", edited.replace("× headScale)", "× 0.25)", 1))
    wrong = r.call("run", "decoder.tes", "--dims", DIMS, data=data)
    if wrong == expected:
        raise RuntimeError("fixture cannot detect a stale attention scale")
    print("  one-head edit differs from the two-head reference")
    r.write("decoder.tes", edited)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tessera", type=Path)
    parser.add_argument("--verbose", action="store_true", help="include complete CLI stdout")
    args = parser.parse_args()
    for workflow in (statistics, checked_helper, decoder):
        with tempfile.TemporaryDirectory(prefix=f"authoring-{workflow.__name__}-") as directory:
            replay = Replay(args.tessera.resolve(), Path(directory), args.verbose)
            workflow(replay)
            replay.totals(workflow.__name__)


if __name__ == "__main__":
    main()

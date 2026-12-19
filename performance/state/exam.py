"""Run from performance/state: python exam.py TARGET/release OUT [SEED]."""

import pathlib
import secrets
import shutil
import subprocess
import sys
import time

release, out = (pathlib.Path(s).resolve() for s in sys.argv[1:3])
out.mkdir(parents=True)
seed = int(sys.argv[3]) if len(sys.argv) > 3 else secrets.randbits(64)
(out / "seed.txt").write_text(f"{seed}\n")
paths = [release / "deps", *release.glob("build/*/*/out")]
compiler = [
    "rustc",
    "--edition=2024",
    "-O",
    "--extern",
    f"tessera={release}/libtessera.rlib",
    *(f"-Ldependency={p}" for p in paths),
]


def stage(d, name):
    subprocess.run([*compiler, f"{name}.rs"], cwd=d, check=True)
    with (d / f"{name}.tsv").open("w") as output:
        subprocess.run(
            ["taskset", "-c", "8", f"./{name}", str(seed)],
            cwd=d,
            stdout=output,
            check=True,
            timeout=60,
        )


def run(d, source):
    for name in ("prepare.rs", "measure.rs", "train.txt"):
        shutil.copy(name, d)
    shutil.copy(source.with_suffix(".tes"), d / "task.tes")
    shutil.copy(source.with_suffix(".rs"), d / "hand.rs")
    stage(d, "prepare")
    stage(d, "measure")
    seen = {}
    with (d / "lean.tsv").open("w") as log:
        print("arm\tproof\tms", file=log)
        for arm in ("cold", "warm", "long"):
            path = d / f"Proof{arm}.lean"
            if not path.exists():
                print(arm, "unavailable", "-", sep="\t", file=log)
                continue
            text = path.read_bytes()
            if text in seen:
                print(arm, "same:" + seen[text], "-", sep="\t", file=log)
                continue
            seen[text] = arm
            start = time.monotonic_ns()
            try:
                p = subprocess.run(
                    ["lean", "-DwarningAsError=true", path],
                    capture_output=True,
                    check=False,
                    timeout=30,
                )
                result = "pass" if not p.returncode else "reject"
                if p.returncode:
                    (d / f"{arm}.log").write_bytes(p.stdout + p.stderr)
            except subprocess.TimeoutExpired:
                result = "timeout"
            print(
                arm,
                result,
                (time.monotonic_ns() - start) // 1000000,
                sep="\t",
                file=log,
            )


for group in ("a", "b"):
    for i in range(1, 4):
        folder = out / f"{group}{i}"
        folder.mkdir()
        try:
            run(folder, pathlib.Path(group, str(i)))
        except (OSError, subprocess.SubprocessError) as e:
            (folder / "failed.txt").write_text(str(e))
            print(folder, e)

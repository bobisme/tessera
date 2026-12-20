"""From performance/agents: run.py <target/release> <new directory> [seed].

The migrated sources require a build with .tes specification support.
For the historical frozen run use its original runner and fixtures together.
"""

import os
import pathlib
import secrets
import subprocess
import sys
import time

release, out = (pathlib.Path(s).resolve() for s in sys.argv[1:3])
out.mkdir(parents=True)
seed = int(sys.argv[3]) if len(sys.argv) > 3 else secrets.randbits(64)
(out / "seed.txt").write_text(f"{seed}\n")
os.environ["TESSERA_CACHE_DIR"] = str(out / "proofs")
with (out / "certification.tsv").open("w") as log:
    print("task\tpass\tms\tstatus", file=log)
    for task in range(1, 4):
        for attempt in ("first", "repeat"):
            start = time.monotonic_ns()
            p = subprocess.run(
                [
                    release / "tessera",
                    "synth",
                    f"synth/{task}.tes",
                    "--certify",
                    "--source",
                ],
                check=False,
                stdout=subprocess.PIPE,
            )
            print(
                task,
                attempt,
                (time.monotonic_ns() - start) // 1000000,
                p.returncode,
                sep="\t",
                file=log,
            )
            if attempt == "first" and not p.returncode:
                (out / f"{task}.tes").write_bytes(p.stdout)
paths = [release / "deps", *release.glob("build/*/*/out")]
subprocess.run(
    [
        "rustc",
        "--edition=2024",
        "-O",
        "judge.rs",
        "--extern",
        f"tessera={release}/libtessera.rlib",
        *(f"-Ldependency={p}" for p in paths),
        "-o",
        out / "judge",
    ],
    check=True,
)
with (out / "scores.tsv").open("w") as scores:
    subprocess.run(
        ["taskset", "-c", "8", out / "judge", str(seed), out], stdout=scores, check=True
    )

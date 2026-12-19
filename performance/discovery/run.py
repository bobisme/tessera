"""Run from the repo root inside mise x lean@4.36.0 -- python ..."""
import argparse
import csv
import os
from pathlib import Path
import secrets
import statistics
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("output", type=Path)
    parser.add_argument("--seed", type=int)
    parser.add_argument("--cpu", type=int, default=8)
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=False)
    seed = secrets.randbits(64) if args.seed is None else args.seed
    revision = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    (out / "seed.txt").write_text(f"{seed}\n{revision}\n")
    print(f"seed={seed} revision={revision}", flush=True)
    with tempfile.TemporaryDirectory() as tmp:
        env = dict(os.environ, TESSERA_DISCOVERY_DIR=tmp, TESSERA_DISCOVERY_SEED=str(seed))
        subprocess.run(["taskset", "-c", str(args.cpu), "cargo", "test", "--locked",
                        "--release", "--lib", "composite::discovery::seeded_trial",
                        "--", "--exact", "--ignored", "--nocapture"], env=env, check=True)
        rows = []
        for row in csv.reader((Path(tmp) / "cases.tsv").read_text().splitlines(), delimiter="\t"):
            case, family, n, plan, t, rust, source = row
            proof = Path(tmp) / f"{case}.lean"
            status = "skipped"
            if plan != "direct":
                status = "unavailable"
                if proof.exists():
                    try:
                        check = subprocess.run(["lean", str(proof)], capture_output=True,
                                               timeout=30, text=True)
                        status = "pass" if check.returncode == 0 else "rejected"
                        if status != "pass":
                            (out / f"{case}.log").write_text(check.stdout + check.stderr)
                    except subprocess.TimeoutExpired:
                        status = "timeout"
                else:
                    (out / f"{case}.log").write_text((Path(tmp) / f"{case}.err").read_text())
            rows.append([case, family, n, plan, t, rust, status, source])
        assert [int(r[0]) for r in rows] == list(range(48))
        with (out / "results.tsv").open("w") as f:
            writer = csv.writer(f, delimiter="\t", lineterminator="\n")
            writer.writerow("id family n plan tessera_ns rust_ns lean source".split())
            writer.writerows(rows)
        for group in sorted({r[1] for r in rows}) + ["all"]:
            cases = [r for r in rows if group in (r[1], "all")]
            ratios = [int(r[4]) / int(r[5]) for r in cases]
            selected = sum(r[3] != "direct" for r in cases)
            passed = sum(r[6] == "pass" for r in cases)
            print(f"{group}: {selected}/{len(cases)} selected, Lean {passed}/{selected}, "
                  f"median time ratio {statistics.median(ratios):.3f}, "
                  f"{sum(x < .95 for x in ratios)} wins, {sum(x > 1.05 for x in ratios)} losses")


if __name__ == "__main__":
    main()

"""Measure launch and text-to-text latency. Run under the desired CPU affinity."""

import argparse
from pathlib import Path
import subprocess
from time import perf_counter_ns


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("case")
    parser.add_argument("seed", type=int)
    args = parser.parse_args()
    binary = args.binary.resolve()
    payload = subprocess.check_output([binary, "emit", args.case, str(args.seed)])
    commands = {
        "noop": ["noop"],
        **{arm: ["once", arm] for arm in ["simple", "tuned", "forced", "guarded"]},
    }
    samples = {arm: [] for arm in commands}
    expected = subprocess.check_output([binary, "once", "simple"], input=payload)
    arms = list(commands)
    for turn in range(11):
        for arm in arms[turn % len(arms) :] + arms[: turn % len(arms)]:
            start = perf_counter_ns()
            output = subprocess.check_output(
                [binary, *commands[arm]], input=None if arm == "noop" else payload
            )
            samples[arm].append(perf_counter_ns() - start)
            assert output == (b"" if arm == "noop" else expected), arm
    print(f"# {args.case} seed={args.seed} input_bytes={len(payload)}")
    print("arm\tmin_ns\tmedian_ns\tmax_ns")
    for arm, elapsed in samples.items():
        elapsed.sort()
        print(f"{arm}\t{elapsed[0]}\t{elapsed[5]}\t{elapsed[-1]}")


if __name__ == "__main__":
    main()

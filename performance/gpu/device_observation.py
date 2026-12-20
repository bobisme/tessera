#!/usr/bin/env python3
"""Bounded resident XOR measurement; uses an already-built cuda-tree binary."""

import argparse
import json
import os
from pathlib import Path
from statistics import median
import subprocess
import tempfile
from time import perf_counter_ns


POLICIES = ("off", "metadata", "scalar", "tensor")
WARMUP = 5
TRIALS = 8
STEPS = 4
BLOCKS = 5


def trial(binary, fixture, policy):
    command = [binary, "--session", "--dims", "n=4,d=3,h=3,k=1"]
    if policy != "off":
        command += ["--observe", policy]
    env = dict(os.environ, TESSERA_GPU_GRAPH="1", TESSERA_GPU_TF32="0")
    env.pop("TESSERA_GPU_TILES", None)
    env.pop("TESSERA_GPU_FUSE", None)
    # A regular file prevents a full diagnostic pipe from blocking a trial.
    with tempfile.TemporaryFile(mode="w+t") as diagnostics:
        with subprocess.Popen(
            command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=diagnostics, text=True, env=env,
        ) as child:
            def exchange(text):
                child.stdin.write(text + "\n")
                child.stdin.flush()
                return child.stdout.readline().strip()

            def expect(text, answer):
                got = exchange(text)
                if got != answer:
                    raise RuntimeError(f"{text}: expected {answer!r}, got {got!r}")

            expect("load " + fixture, "ready")
            for _ in range(WARMUP):
                expect(f"step {STEPS} 0.05", f"ok {STEPS}")
            times = []
            for _ in range(TRIALS):
                start = perf_counter_ns()
                expect(f"step {STEPS} 0.05", f"ok {STEPS}")
                times.append(perf_counter_ns() - start)
            final = exchange("loss")
            float(final)
            expect("quit", "bye")
            if child.wait() != 0:
                raise RuntimeError(f"session exited with status {child.returncode}")
        diagnostics.seek(0)
        prefix = "device-observation "
        rows = [
            json.loads(line.removeprefix(prefix))
            for line in diagnostics if line.startswith(prefix)
        ]
    result = {"wall_ns_per_batch": times, "loss": final}
    if policy != "off":
        if rows[0]["training"]["path"] != "captured":
            raise RuntimeError("training graph was not captured")
        if len(rows) != 3 + WARMUP + TRIALS or rows[-1]["command"] != "loss":
            raise RuntimeError("incomplete observation output")
        before = rows[1 + WARMUP]
        measured = rows[2 + WARMUP:-1]
        after = measured[-1]
        if after["accepted"] != after["completed"] or after["failed_calls"]:
            raise RuntimeError("incomplete device work")
        summary_kind = "not_requested" if policy == "metadata" else policy
        if any(row["summary"]["kind"] != summary_kind for row in measured):
            raise RuntimeError(f"incomplete {policy} summary")
        result.update(
            training_template_launches=rows[0]["training"]["template_launches"],
            traffic={key: value - before["accepted"][key]
                     for key, value in after["accepted"].items()},
            device_us_per_batch=[row["device_batch_us"] for row in measured],
            summary_bytes=sum(row["summary"].get("copied_bytes", 0) for row in measured),
            summary_scanned_bytes=sum(row["summary"].get("scanned_bytes", 0) for row in measured),
            summary_blocking_reads=sum(row["summary"].get("blocking_reads", 0) for row in measured),
        )
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    args = parser.parse_args()
    fixture = (Path(__file__).resolve().parents[2] / "examples/gpu-xor.input").read_text().strip()
    throughputs = {policy: [] for policy in POLICIES}
    batches = {policy: [] for policy in POLICIES}
    device = {policy: [] for policy in POLICIES}
    print(f"resident XOR: {BLOCKS} rotated blocks, {WARMUP} warmups and {TRIALS} measured batches of {STEPS} steps per process")
    for block in range(BLOCKS):
        order = POLICIES[block % len(POLICIES):] + POLICIES[:block % len(POLICIES)]
        results = {}
        for policy in order:
            result = trial(str(args.binary.resolve()), fixture, policy)
            results[policy] = result
            samples = result["wall_ns_per_batch"]
            batches[policy].extend(samples)
            throughputs[policy].append(1e9 * STEPS / median(samples))
            device[policy].extend(us for us in result.get("device_us_per_batch", []) if us is not None)
            print(json.dumps({"block": block + 1, "policy": policy, **result}), flush=True)
        if len({result["loss"] for result in results.values()}) != 1:
            raise RuntimeError(f"different losses in block {block + 1}")
    for policy in POLICIES:
        ratios = [a / b for a, b in zip(throughputs[policy], throughputs["off"])]
        print(f"{policy}: median_batch_us={median(batches[policy]) / 1000:.3f} "
              f"median_paired_throughput_ratio={median(ratios):.3f} "
              f"ratio_range={min(ratios):.3f}..{max(ratios):.3f} "
              f"median_device_us={round(median(device[policy]), 3) if device[policy] else 'unavailable'} "
              f"device_intervals={len(device[policy])}/{BLOCKS * TRIALS}")


if __name__ == "__main__":
    main()

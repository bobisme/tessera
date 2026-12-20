#!/usr/bin/env python3
"""Build and measure the pre-probe baseline and current CPU observation."""

import argparse
from contextlib import ExitStack
import csv
import gzip
import hashlib
import json
import math
import os
from pathlib import Path
import random
import statistics
import subprocess as sp

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
BASELINE = "013f8d2f931e855d384d481655958e2a18844e45"
SEED = 17233
WARMUPS = 5
PAIRS = 30
FLAGS = ["--edition=2024", "-O", "-Ctarget-cpu=native", "-Ccodegen-units=1"]
FIELDS = ["elapsed_ns", "calls", "events", "dropped", "artifact_bytes"]


def output(*args, **kwargs):
    return sp.check_output(args, text=True, **kwargs).strip()


def write_rows(path, fields, rows):
    with path.open("w") as stream:
        writer = csv.writer(stream, delimiter="\t", lineterminator="\n")
        writer.writerow(fields)
        writer.writerows(rows)


def build(root, build_cpus):
    target = ROOT / "target"
    target.mkdir(exist_ok=True)
    work = target / "observe-pairs"
    work.mkdir(exist_ok=True)
    env = os.environ | {
        "TMPDIR": str(target),
        "CARGO_PROFILE_DEV_DEBUG": "0",
        "CARGO_INCREMENTAL": "0",
        "CARGO_BUILD_JOBS": "3",
    }
    # The baseline snapshot is confined to a fresh directory in this workspace.
    if not (root / "Cargo.toml").is_file():
        root.mkdir(exist_ok=True)
        archive = sp.check_output(["git", "archive", BASELINE], cwd=ROOT)
        sp.run(["tar", "-x", "-C", root], input=archive, check=True)
    for side, source, cargo_target in (
        ("baseline", root, root / "target"),
        ("current", ROOT, target / "observe-current"),
    ):
        native = work / side
        native.mkdir(exist_ok=True)
        prefix = ["taskset", "-c", build_cpus]
        messages = output(*prefix, "cargo", "build", "--release", "--offline", "--lib", "--bin",
                          "tessera", "--target-dir", cargo_target, "--message-format=json",
                          env=env, cwd=source)
        search = set()
        for line in messages.splitlines():
            message = json.loads(line)
            for path in message.get("filenames", ()):
                if path.endswith((".rlib", ".so")):
                    search.add("dependency=" + str(Path(path).parent))
            search.update(message.get("linked_paths", ()))
        release = cargo_target / "release"
        command = prefix + ["rustc", *FLAGS, "--extern", f"tessera={release}/libtessera.rlib",
                            "--check-cfg=cfg(observation)", HERE / "worker.rs"]
        for path in sorted(search):
            command += ["-L", path]
        sp.run(command + ["-o", native / "off"], env=env, check=True)
        if side == "current":
            sp.run(command + ["--cfg", "observation", "-o", native / "observe"],
                   env=env, check=True)
        sp.run(prefix + [native / "off", native], env=env, check=True)
        sp.run(prefix + ["rustc", *FLAGS, "-Adead_code", "native.rs", "-o", "native"],
               cwd=native, env=env, check=True)
        (native / "cli").write_bytes((release / "tessera").read_bytes())
        (native / "cli").chmod(0o755)
    return work


def ask(process, name, fixture, mode, kind):
    process.stdin.write(f"{name} {fixture} {mode} {kind}\n")
    process.stdin.flush()
    line = process.stdout.readline().rstrip("\n")
    assert line, (name, fixture, mode, kind)
    return line


def timed(process, name, fixture, mode):
    values = list(map(int, ask(process, name, fixture, mode, "batch").split("\t")))
    assert len(values) == len(FIELDS) and values[0] >= 2_000_000 and values[1] >= 16
    return values


def paired_interval(a, b, rng):
    ratios = [right / left for left, right in zip(a, b, strict=True)]
    boot = sorted(statistics.median(rng.choices(ratios, k=len(ratios))) for _ in range(4000))
    return statistics.median(ratios), boot[100], boot[3899]


def check_loss(trial, result):
    _, name, fixture, _, _, _, mode = trial
    _, calls, retained, dropped, _ = result
    events = {("sum", "ok"): 2, ("day1", "ok"): 8, ("day1", "error"): 4}.get(
        (name, fixture), 0,
    )
    selected = {"sample": (calls + 99) // 100, "detail": calls}.get(mode, 0)
    assert retained == selected * events, (trial, result)
    assert dropped == (calls * events if mode == "full" else 0), (trial, result)


def graph_cases():
    yield "empty", "empty", "harness", "baseline/off", "off", "current/off", "off"
    for name, fixture in (("sum", "ok"), ("day1", "ok"), ("day1", "error")):
        yield "graph", name, fixture, "baseline/off", "off", "current/off", "off"
        modes = ["sample", "detail", "full"]
        if name == "sum":
            modes.append("counter")
        for mode in modes:
            yield "graph", name, fixture, "current/off", "off", "current/observe", mode


def cases():
    yield from graph_cases()
    for fixture in ("frozen", "unseen"):
        for row in (HERE / "../frozen/cases.txt").read_text().splitlines():
            yield "native", row.split("\t")[0], fixture, "baseline/native", "off", "current/native", "off"


def sample(work, cpu, destination):
    rng = random.Random(SEED)
    trials = list(cases())
    raw = {trial: [] for trial in trials}
    with ExitStack() as stack:
        workers = {}
        for worker in sorted({trial[i] for trial in trials for i in (3, 5)}):
            process = stack.enter_context(sp.Popen(
                ["taskset", "-c", str(cpu), work / worker], stdin=sp.PIPE,
                stdout=sp.PIPE, text=True,
            ))
            stack.callback(process.terminate)
            workers[worker] = process
        for group, name, fixture, left, a_mode, right, b_mode in trials:
            if group == "empty":
                continue
            a = ask(workers[left], name, fixture, a_mode, "verify")
            b = ask(workers[right], name, fixture, b_mode, "verify")
            assert a == b, (name, fixture, a_mode, b_mode, a, b)
        for repetition in range(-WARMUPS, PAIRS):
            rng.shuffle(trials)
            for trial in trials:
                group, name, fixture, left, a_mode, right, b_mode = trial
                if repetition < 0 or repetition % 2 == 0:
                    a_first = rng.getrandbits(1)
                else:
                    a_first = not raw[trial][-1][1]
                a_args = (workers[left], name, fixture, a_mode)
                b_args = (workers[right], name, fixture, b_mode)
                if a_first:
                    a = timed(*a_args)
                    b = timed(*b_args)
                else:
                    b = timed(*b_args)
                    a = timed(*a_args)
                check_loss(trial, b)
                if repetition >= 0:
                    raw[trial].append((repetition, int(a_first), a, b))
        drains = []
        for name, fixture in (("sum", "ok"), ("day1", "ok"), ("day1", "error")):
            args = (workers["current/observe"], name, fixture, "drain")
            for repetition in range(-WARMUPS, PAIRS):
                row = timed(*args)
                if repetition >= 0:
                    drains.append((name, fixture, repetition, *row))
    write_rows(destination / "drain.tsv", ["case", "fixture", "trial", *FIELDS], drains)
    path = destination / "pairs.tsv"
    write_rows(path, ["group", "case", "fixture", "a_worker", "a_mode", "b_worker", "b_mode",
                      "pair", "a_first", *("a_" + f for f in FIELDS), *("b_" + f for f in FIELDS)],
               ((*trial, repetition, a_first, *a, *b) for trial in sorted(raw)
                for repetition, a_first, a, b in raw[trial]))
    path.with_suffix(".tsv.gz").write_bytes(gzip.compress(path.read_bytes(), mtime=0))
    path.unlink()
    summarize(raw, destination)


def summarize(raw, destination):
    rng = random.Random(SEED + 1)
    rows = []
    for trial, values in sorted(raw.items()):
        assert len(values) == PAIRS
        a_ns = [a[0] / a[1] for _, _, a, _ in values]
        b_ns = [b[0] / b[1] for _, _, _, b in values]
        midpoint, low, high = paired_interval(a_ns, b_ns, rng)
        totals = [sum(b[i] for _, _, _, b in values) for i in (1, 2, 3)]
        rows.append((*trial, *(f"{x:.6f}" for x in (
            statistics.median(a_ns), statistics.median(b_ns), midpoint, low, high,
        )), *totals))
    write_rows(destination / "intervals.tsv",
               ["group", "case", "fixture", "a_worker", "a_mode", "b_worker", "b_mode",
                "a_ns_per_call", "b_ns_per_call", "median_ratio", "ci_low", "ci_high",
                "b_calls", "b_events", "b_dropped"], rows)
    for fixture in ("frozen", "unseen"):
        native = [row for row in rows if row[0] == "native" and row[2] == fixture]
        worst = max(native, key=lambda row: float(row[9]))
        print(f"{fixture}: geometric mean {math.exp(statistics.mean(math.log(float(row[9])) for row in native)):.6f}; "
              f"worst {worst[1]} {worst[9]} ({worst[10]}, {worst[11]}); "
              f"above 1% (interval lower bound): {sum(float(row[10]) > 1.01 for row in native)}/50")


def manifest(work, cpu, phase):
    fields = {
        "phase": phase,
        "current": output("git", "rev-parse", "HEAD", cwd=ROOT),
        "baseline": BASELINE,
        "rustc": output("rustc", "-Vv"),
        "flags": "Cargo release defaults; workers and native: " + " ".join(FLAGS),
        "kernel": output("uname", "-sr"),
        "CPU": output("lscpu", "-p=cpu,core,socket,cache"),
        "selected CPU": cpu,
        "policy": output("cat", "/sys/devices/system/cpu/cpu"
                         f"{cpu}/cpufreq/scaling_governor",
                         f"/sys/devices/system/cpu/cpu{cpu}/cpufreq/energy_performance_preference",
                         f"/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list"),
        "processes": "\n".join(output("ps", "-eo", "pid,psr,pcpu,comm", "--sort=-pcpu").splitlines()[:21]),
        "CPU jiffies": "\n".join(Path("/proc/stat").read_text().splitlines()[:65]),
        "load averages": Path("/proc/loadavg").read_text().strip(),
    }
    for side in ("baseline", "current"):
        for binary in sorted(p for p in (work / side).iterdir() if p.name in ("cli", "off", "observe", "native")):
            fields[f"{side}/{binary.name}"] = (
                f"{hashlib.sha256(binary.read_bytes()).hexdigest()} {binary.stat().st_size} bytes\n"
                + output("size", binary)
            )
    differences = [i for i in range(50) if (work / "baseline" / f"m{i}.rs").read_bytes()
                   != (work / "current" / f"m{i}.rs").read_bytes()]
    fields["different generated modules (zero-based frozen case numbers)"] = differences
    return "\n".join(f"{key}: {value}" for key, value in fields.items()) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cpu", type=int, required=True)
    parser.add_argument("--build-cpus", default="8-15")
    parser.add_argument("--reuse-build", action="store_true", help="use existing worker binaries")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    work = ROOT / "target/observe-pairs"
    if not args.reuse_build:
        work = build(ROOT / "target/observe-baseline", args.build_cpus)
    args.out.mkdir(parents=True, exist_ok=True)
    before = manifest(work, args.cpu, "before")
    sample(work, args.cpu, args.out)
    (args.out / "host.txt").write_text(before + "\n" + manifest(work, args.cpu, "after"))


if __name__ == "__main__":
    main()

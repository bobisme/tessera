"""Linux only. Run from the repository root, passing build.sh's output directory."""
from contextlib import ExitStack
import csv
import os
from pathlib import Path
import subprocess
import sys

candidate = "--candidate" in sys.argv
versions = ("52f634b8", "candidate") if candidate else ("35db1b44", "52f634b8")
cases = ["lf", "pipe", "crlf", "unicode"]
if candidate:
    cases.extend(["prefix", "long"])

def start(stack, cpu, command):
    proc = stack.enter_context(subprocess.Popen(
        ["taskset", "-c", str(cpu), *command], stdin=subprocess.PIPE,
        stdout=subprocess.PIPE, text=True,
    ))
    stack.callback(proc.terminate)
    assert proc.stdout.readline().strip() == "ready"
    return proc


def sched(proc):
    return tuple(map(int, Path(f"/proc/{proc.pid}/schedstat").read_text().split()[:2]))


def batch(proc, case, path):
    cpu, wait = sched(proc)
    print(case, path, file=proc.stdin, flush=True)
    wall = int(proc.stdout.readline())
    end, queued = sched(proc)
    return wall, end - cpu, queued - wait


def run(cpu, writer):
    topology = Path(f"/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list")
    sibling, = set(map(int, topology.read_text().strip().split(","))) - {cpu}
    assert sibling in os.sched_getaffinity(0)
    with ExitStack() as stack:
        old, new = [start(stack, cpu, [Path(sys.argv[1]) / rev / "worker"])
                    for rev in versions]
        # Adjacent before/after and Rust pairs, balancing position and order.
        paths = [(old, 0, "old"), (new, 0, "new"), (new, 1, "split"), (new, 2, "matched")]
        for block, loaded in enumerate([False, True, True, False]):
            with ExitStack() as load:
                if loaded:
                    # One bounded competing thread, never on the timed logical CPU.
                    competitor = start(load, sibling, [sys.executable, "-c",
                        "import time\nstop=time.monotonic()+60\nprint('ready',flush=True)\n"
                        "while time.monotonic()<stop: pass"])
                for i in range(-2, 20):
                    order = paths if i % 4 < 2 else paths[2:] + paths[:2]
                    for j in range(len(cases)):
                        case = (i + j) % len(cases)
                        for proc, path, label in order[::(-1 if i % 2 else 1)]:
                            times = batch(proc, case, path)
                            if i >= 0:
                                writer.writerow([cpu, sibling, int(loaded), block, i,
                                                 cases[case],
                                                 label, *times])
                if loaded:
                    assert competitor.poll() is None


with Path(sys.argv[2]).open("x", newline="") as out:
    writer = csv.writer(out, delimiter="\t", lineterminator="\n")
    writer.writerow(["cpu", "sibling", "load", "block", "round", "case", "path",
                     "wall_ns", "scheduled_ns", "queued_ns"])
    for cpu in [7, 9, 10]:
        run(cpu, writer)

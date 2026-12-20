#!/usr/bin/env python3
"""Measure fresh CLI processes and exercise disabled and local sink behavior."""

import argparse
import gzip
import json
import os
from pathlib import Path
import random
import re
import statistics
import subprocess as sp
import tempfile
import time

from run import PAIRS, ROOT, SEED, WARMUPS, output, paired_interval, write_rows


def launch(argv, directory, cpu, text, rss=None):
    command = ["taskset", "-c", str(cpu), *argv]
    if rss is not None:
        command = ["/usr/bin/time", "-f", "%M", "-o", rss, *command]
    start = time.perf_counter_ns()
    env = {key: value for key, value in os.environ.items()
           if key not in {"LD_LIBRARY_PATH", "LD_PRELOAD", "CUDA_HOME", "CUDA_PATH"}}
    proc = sp.run(command, input=text, capture_output=True, cwd=directory, env=env, timeout=5)
    return proc, time.perf_counter_ns() - start


def check(cpu, out, directory):
    bins = ROOT / "target/observe-pairs"
    source = directory / "private-fixture.tes"
    source.write_bytes((ROOT / "examples/day1.tes").read_bytes())
    unread = directory / "nobody-reads-this.fifo"
    os.mkfifo(unread)
    off_controls = {}
    base = ["run", source, "-"]
    lines = []
    for name, text, status in (("ok", b"1 2 3\n", 0), ("error", b"1 1 2\n", 1)):
        for side in ("baseline", "current"):
            before = set(directory.iterdir())
            proc, _ = launch([bins / side / "cli", *base], directory, cpu, text)
            assert proc.returncode == status, (side, name, proc)
            assert set(directory.iterdir()) == before, (side, name)
            if name in off_controls:
                assert off_controls[name] == (proc.stdout, proc.stderr)
            off_controls[name] = proc.stdout, proc.stderr
        cli = bins / "current/cli"
        proc, _ = launch([cli, *base, "--trace-out", unread], directory, cpu, text)
        assert proc.returncode == status and proc.stdout == off_controls[name][0]
        assert b"cannot publish artifact" in proc.stderr and unread.is_fifo()
        assert all(line in proc.stderr for line in off_controls[name][1].splitlines())
        trace = directory / f"{name}.json"
        proc, _ = launch([cli, *base, "--trace-out", trace], directory, cpu, text)
        assert proc.returncode == status and (proc.stdout, proc.stderr) == off_controls[name]
        artifact = trace.read_bytes()
        assert "private-fixture.tes" not in artifact.decode() and trace.stat().st_mode & 0o777 == 0o600
        valid, _ = launch([cli, "trace", "check", trace], directory, cpu, None)
        assert valid.returncode == 0, valid.stderr
        report = json.loads(valid.stdout)
        assert report["complete"] and report["observed_events"] == (8 if status == 0 else 4)
        trace.write_bytes(artifact[:-1])
        strict, _ = launch([cli, "trace", "check", trace], directory, cpu, None)
        salvaged, _ = launch([cli, "trace", "check", trace, "--salvage"], directory, cpu, None)
        assert strict.returncode != 0 and salvaged.returncode == 0
        report = json.loads(salvaged.stdout)
        assert not report["complete"] and report["dropped"] is None
        lines.append(f"{name}: matching stdout, stderr and status {status}; sealed private trace "
                     f"{len(artifact)} bytes; existing FIFO refused with original application outcome; "
                     "truncated trace requires salvage and has unknown loss")

    for side in ("baseline", "current"):
        trace_log = directory / f"{side}.strace"
        proc, _ = launch(
            ["strace", "-qq", "-f", "-e", "trace=%file,%network,getrandom,write",
             "-e", "raw=getrandom", "-o", trace_log, bins / side / "cli", *base],
            directory, cpu, b"1 2 3\n",
        )
        assert proc.returncode == 0
        trace = trace_log.read_text().replace(str(directory), "<fixture-directory>").replace(
            str(ROOT), "<repo>",
        )
        assert not re.search(r"\b(?:socket|connect|bind|sendto)\(|\.tessera-trace|O_CREAT|O_WRONLY", trace)
        (out / f"{side}-disabled.strace").write_text(trace)
        for executable in ("cli", "off", "native"):
            binary = bins / side / executable
            libraries = output("ldd", binary)
            assert not re.search(r"cuda|sqlite|postgres|mysql|telemetry", libraries, re.I)
            lines.append(f"{side}/{executable} linked libraries: " + ", ".join(
                line.strip().split()[0] for line in libraries.splitlines()
            ))
            if executable != "cli":
                symbols = output("nm", "-C", binary)
                assert not re.search(r"MetadataRecorder|MetadataCapture|execution_dictionary|write_trace|Coverage::", symbols)
                lines.append(f"{side}/{executable}: no collector, dictionary or encoder symbols")
    work = bins / "current"
    for executable, pattern in (("off", "execute_checked|body_recording|execute_node"),
                                ("native", "m[0-9]+::kernel")):
        symbols = output("nm", "-S", "-C", work / executable)
        selected = [line for line in symbols.splitlines() if re.search(pattern, line)]
        (out / f"{executable}-hot-symbols.txt").write_text("\n".join(selected) + "\n")
    for side in ("baseline", "current"):
        binary = bins / side / "off"
        symbols = output("nm", "-S", "-C", binary).splitlines()
        assembly = []
        for line in symbols:
            if not re.search(r"<tessera::Graph>::(execute_checked|body_checked|execute_node)$", line):
                continue
            start, length = (int(value, 16) for value in line.split()[:2])
            assembly.append(output("objdump", "-dC", f"--start-address={start}",
                                   f"--stop-address={start + length}", binary))
        assert any("<tessera::Graph>::execute_checked" in section and "\tcall" in section
                   for section in assembly)
        (out / f"{side}-hot.asm.gz").write_bytes(gzip.compress("\n\n".join(assembly).encode(), mtime=0))
    (out / "checks.txt").write_text("\n".join(lines) + "\n")
    return off_controls, base


def startup(cpu, out, directory, controls, base):
    rng = random.Random(SEED)
    bins = ROOT / "target/observe-pairs"
    trials = [(fixture, arm) for fixture in controls for arm in ("off", "trace")]
    rows = []
    next_order = {}
    rss_file = directory / "rss"
    trace = directory / "startup.json"
    for repeat in range(-WARMUPS, PAIRS):
        rng.shuffle(trials)
        for fixture, arm in trials:
            if repeat < 0 or repeat % 2 == 0:
                first = rng.getrandbits(1)
                if repeat >= 0:
                    next_order[fixture, arm] = not first
            else:
                first = next_order[fixture, arm]
            a = [bins / ("baseline" if arm == "off" else "current") / "cli", *base]
            b = [bins / "current/cli", *base]
            if arm == "trace":
                b += ["--trace-out", trace]
            text = b"1 2 3\n" if fixture == "ok" else b"1 1 2\n"
            result = {}
            for label, command in ([("a", a), ("b", b)] if first else [("b", b), ("a", a)]):
                proc, ns = launch(command, directory, cpu, text, rss_file)
                assert (proc.stdout, proc.stderr) == controls[fixture]
                assert proc.returncode == (0 if fixture == "ok" else 1)
                result[label] = ns, int(rss_file.read_text().splitlines()[-1])
            size = trace.stat().st_size if arm == "trace" else 0
            trace.unlink(missing_ok=True)
            if repeat >= 0:
                rows.append((fixture, arm, repeat, int(first), *result["a"], *result["b"], size))
    write_rows(out / "startup.tsv", ["fixture", "current_mode", "pair", "a_first",
              "a_elapsed_ns", "a_maxrss_kib", "b_elapsed_ns", "b_maxrss_kib", "b_artifact_bytes"], rows)
    intervals = []
    for fixture, arm in sorted(trials):
        selected = [row for row in rows if row[:2] == (fixture, arm)]
        medians = [statistics.median(row[i] for row in selected) for i in range(4, 9)]
        paired = []
        for a, b in ((4, 6), (5, 7)):
            paired.extend(paired_interval([row[a] for row in selected], [row[b] for row in selected], rng))
        intervals.append((fixture, arm, *medians, *(f"{x:.6f}" for x in paired)))
        print(f"{fixture}/{arm}: process e2e {medians[0]/1e6:.3f} → {medians[2]/1e6:.3f} ms; "
              f"median peak RSS {medians[1]:g} → {medians[3]:g} KiB; artifact {medians[4]:g} bytes")
    write_rows(out / "startup-intervals.tsv", ["fixture", "current_mode", "a_elapsed_ns",
               "a_maxrss_kib", "b_elapsed_ns", "b_maxrss_kib", "b_artifact_bytes", "time_ratio",
               "time_ci_low", "time_ci_high", "rss_ratio", "rss_ci_low", "rss_ci_high"], intervals)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cpu", type=int, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--checks-only", action="store_true", help="skip the startup timing trials")
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=ROOT / "target", prefix="observe-check-") as tmp:
        directory = Path(tmp)
        controls, base = check(args.cpu, args.out, directory)
        if not args.checks_only:
            startup(args.cpu, args.out, directory, controls, base)


if __name__ == "__main__":
    main()

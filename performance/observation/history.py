"""Measure warm snapshot lookup and a cross-run count, on a pinned CPU.

Build with cargo build --offline --bin tessera. From the checkout, run:
  TMPDIR="$PWD/target/tmp" taskset -c CPU python3 \
    performance/observation/history.py target/debug/tessera > target/tmp/history.tsv
"""

import json
import os
from pathlib import Path
import platform
import random
import sqlite3
import statistics
import subprocess
import sys
import tempfile
import time


def measure(workload, count, baseline, candidate, batch):
    rng = random.Random(1729)
    samples = []
    for trial in range(35):
        order = [baseline, candidate]
        rng.shuffle(order)
        times = {}
        for func in order:
            start = time.perf_counter_ns()
            for _ in range(batch):
                func()
            times[func] = (time.perf_counter_ns() - start) / batch
        if trial >= 5:
            samples.append((times[baseline], times[candidate]))

    left, right = zip(*samples)
    ratios = [b / a for a, b in samples]
    bootstrap = sorted(statistics.median(rng.choices(ratios, k=30)) for _ in range(10_000))
    print(f"{workload} {count}: {statistics.median(left):.0f} vs"
          f" {statistics.median(right):.0f} ns/query;"
          f" paired ratio {statistics.median(ratios):.3f}"
          f" (95% bootstrap {bootstrap[250]:.3f}–{bootstrap[9749]:.3f})")
    print(f"  raw paired ns: {[(round(a), round(b)) for a, b in samples]}")


def benchmark(binary, root):
    state = root / "state"
    store = state / "tessera" / "trace-history"
    env = dict(os.environ, XDG_STATE_HOME=str(state))
    source = Path("examples/day1.tes").resolve()
    raw = root / "raw"

    def cli(*args, **kwargs):
        return subprocess.run([binary, *args], env=env, capture_output=True, **kwargs)

    print(f"Host: {platform.machine()} {platform.release()}; CPUs {sorted(os.sched_getaffinity(0))}")
    print(f"Python {platform.python_version()}; SQLite {sqlite3.sqlite_version}; seed 1729")
    print(f"Fixture: {source.name}; 1 2 3 succeeds, 1 1 2 fails; 5 warmups, 30 randomized pairs")
    assert cli("run", source, "-", "--trace-history", input=b"1 2 3").returncode == 0
    first, = store.glob("*.json")
    success = first.read_bytes()
    assert cli("run", source, "-", "--trace-history", input=b"1 1 2").returncode != 0
    second = store / "tessera-history-0000000000000002.json"
    failure = second.read_bytes()
    second.unlink()
    raw.write_bytes(success)
    raw.chmod(0o600)
    print(f"Artifact bytes: {len(success)} successful, {len(failure)} failed")

    def direct():
        return cli("trace", "query", raw, check=True).stdout

    def latest():
        return cli("trace", "last", check=True).stdout

    paths = [first]
    for count in (1, 128, 1024):
        for i in range(len(paths) + 1, count + 1):
            path = store / f"tessera-history-{i:016x}.json"
            path.write_bytes(failure if i % 2 == 0 else success)
            path.chmod(0o600)
            paths.append(path)
        raw.write_bytes(paths[-1].read_bytes())
        assert direct() == latest()
        measure("CLI direct vs last", count, direct, latest, 5)

        # A deliberately small proxy for an as-yet unsupported cross-run
        # query. These controlled files were copied from sealed CLI fixtures.
        # The proxy measures decoding and a precomputed summary, not policy
        # checks, full Tessera validation, concurrent refresh or expiry.
        def failures():
            for path in paths:
                yield json.loads(path.read_bytes())["trailer"]["application"] == "failed"

        def scan():
            return sum(failures())

        db_path = root / f"count-{count}.sqlite"
        db_path.touch(mode=0o600)
        with sqlite3.connect(db_path) as db:
            start = time.perf_counter_ns()
            db.execute("CREATE TABLE snapshots (id INTEGER PRIMARY KEY, failed INTEGER NOT NULL)")
            with db:
                db.executemany("INSERT INTO snapshots VALUES (?, ?)", enumerate(failures()))
            print(f"Transactional proxy import {count}: {time.perf_counter_ns() - start} ns;"
                  f" {db_path.stat().st_size} bytes")

            def indexed():
                return db.execute("SELECT sum(failed) FROM snapshots").fetchone()[0]

            assert indexed() == scan() == count // 2
            measure("Proxy JSON scan vs SQLite count", count, scan, indexed, 5)


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve(strict=True)
    temp = Path(os.environ["TMPDIR"])
    assert temp.is_absolute()
    with tempfile.TemporaryDirectory(prefix="trace-history-", dir=temp) as directory:
        benchmark(binary, Path(directory))

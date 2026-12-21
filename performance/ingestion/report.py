#!/usr/bin/env python3
"""Materialize ingestion fixtures or measure the compiled report against a streaming reference."""

import argparse
import json
from pathlib import Path
import random
import statistics
import subprocess
import sys
import tempfile
import time

SCRIPT = Path(__file__).resolve()
FIXTURES = SCRIPT.parents[2] / "tests/fixtures/native-deployment/ingestion"
BUDGET = 32 * 1024 * 1024
READ_OPTIONS = ["--read=registry.jsonl", "--read=events.frames"]


def render(rows, migrated, matched, sites):
    entries = ", ".join(f"({json.dumps(site, ensure_ascii=False)}, {total})"
                        for site, total in sites.items())
    return (f"⟨result: Ok(⟨rows: {rows} ∥ migrated: {migrated} ∥ matched: {matched} "
            f"∥ sites: [{entries}]⟩)⟩\n").encode()


def frame(row):
    return len(row).to_bytes(2, "big") + row


def fixture(root, name, repetitions=1):
    root.mkdir(parents=True, exist_ok=True)
    (root / "registry.jsonl").write_bytes((FIXTURES / "registry.jsonl").read_bytes())
    rows = (FIXTURES / f"{name}.txt").read_bytes().splitlines()
    (root / "events.frames").write_bytes(b"".join(map(frame, rows)) * repetitions)


def object_fields(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("duplicate object field")
    return result


def valid_name(text):
    return isinstance(text, str) and 1 <= len(text) <= 32


def reference(root):
    registry = {}
    raw = (root / "registry.jsonl").read_bytes()
    assert len(raw) <= 8192
    lines = raw.splitlines()
    assert len(lines) <= 64
    for line in lines:
        entry = json.loads(line.decode(), object_pairs_hook=object_fields)
        assert entry.keys() == {"device", "site"}
        assert valid_name(entry["device"]) and valid_name(entry["site"])
        registry.setdefault(entry["device"], []).append(entry["site"])

    rows = migrated = matched = 0
    sites = {}
    with (root / "events.frames").open("rb") as stream:
        while header := stream.read(2):
            size = int.from_bytes(header, "big")
            assert len(header) == 2 and 1 <= size <= 4096 and rows < 1_000_000
            data = stream.read(size)
            assert len(data) == size
            body = json.loads(data[1:].decode(), object_pairs_hook=object_fields)
            if data[:1] == b"L":
                version, fields = body
                assert type(version) is int and version == 1
                assert [field for field, _ in fields] == ["device", "cents"]
                device, amount = [value for _, value in fields]
                accepted = True
                migrated += 1
            else:
                assert data[:1] == b"C" and body.keys() == {"device", "amount", "accepted"}
                device, amount, accepted = body["device"], body["amount"], body["accepted"]
            assert valid_name(device) and type(amount) is int and 0 <= amount <= 1_000_000
            assert type(accepted) is bool
            rows += 1
            if accepted:
                for site in registry.get(device, ()):
                    sites[site] = sites.get(site, 0) + amount
                    matched += 1
    return render(rows, migrated, matched, sites)


def unseen(root, seed, rows, padded):
    rng = random.Random(seed)
    devices = ["river", "pine", "🌧", "hill", "unknown"]
    sites = ["north", "南", "coast", "plain"]
    registry = [(rng.choice(devices[:-1]), rng.choice(sites)) for _ in range(13)]
    (root / "registry.jsonl").write_text("".join(
        json.dumps({"site": site, "device": device}, ensure_ascii=False) + "\n"
        for device, site in registry), encoding="utf-8")
    totals = {}
    migrated = matched = 0
    with (root / "events.frames").open("wb") as stream:
        for _ in range(rows):
            device = rng.choice(devices)
            amount = rng.randrange(1_000_001)
            legacy = rng.randrange(4) == 0
            accepted = legacy or rng.randrange(5) != 0
            if legacy:
                row = "L" + json.dumps([1, [["device", device], ["cents", amount]]],
                                       ensure_ascii=False)
                migrated += 1
            else:
                row = "C" + json.dumps({"accepted": accepted, "amount": amount, "device": device},
                                       ensure_ascii=False)
            row = row.encode("utf-8")
            if padded:
                row = row.ljust(rng.randrange(3072, 4097), b" ")
            stream.write(frame(row))
            # Independent oracle uses the pre-serialization values and a direct
            # left-to-right registry scan, including repeated matches.
            if accepted:
                for key, site in registry:
                    if key == device:
                        totals[site] = totals.get(site, 0) + amount
                        matched += 1
    return render(rows, migrated, matched, totals)


def measure(command, cwd, expected, rss_file):
    start = time.perf_counter()
    result = subprocess.run(
        ["/usr/bin/time", "-f", "%M", "-o", str(rss_file),
         "/usr/bin/prlimit", f"--as={BUDGET}:{BUDGET}", "--", *command],
        cwd=cwd, env={"LC_ALL": "C.UTF-8"}, stdin=subprocess.DEVNULL,
        capture_output=True, check=True,
    )
    elapsed = time.perf_counter() - start
    assert result.stdout == expected, (command, result.stdout, expected)
    return elapsed, int(rss_file.read_text().strip())


def benchmark(binary, repeats, seed):
    assert repeats > 0
    binary = binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="ingestion-") as tmp:
        root = Path(tmp)
        report_binary = root / "report"
        report_binary.write_bytes(binary.read_bytes())
        report_binary.chmod(0o755)
        data = root / "data"
        data.mkdir()
        print(f"single process per sample, warm filesystem, RLIMIT_AS={BUDGET}, samples={repeats}")
        for workload, rows, padded in [
            ("frozen", 1500, False),
            (f"held-out seed {seed}", 12000, False),
            (f"held-out wide seed {seed + 1}", 12000, True),
        ]:
            if workload == "frozen":
                fixture(data, "positive", repetitions=rows // 5)
                expected = render(rows, 600, 1800, {"west": 1800, "east": 3600})
            else:
                expected = unseen(data, seed + int(padded), rows, padded)
            size = (data / "events.frames").stat().st_size
            assert not padded or size > BUDGET
            if padded:
                # Prove the inherited cap is active for an eager input buffer.
                control = subprocess.run([
                    "/usr/bin/prlimit", f"--as={BUDGET}:{BUDGET}", "--", sys.executable,
                    "-c", "import pathlib, sys; pathlib.Path(sys.argv[1]).read_bytes()",
                    str(data / "events.frames"),
                ], capture_output=True)
                assert control.returncode != 0 and b"MemoryError" in control.stderr, control
            print(f"{workload}: {rows} rows, {size} input bytes")
            commands = [
                ("native", [str(report_binary), f"--fs-root={data}", *READ_OPTIONS]),
                ("Python", [sys.executable, str(SCRIPT), "reference", str(data)]),
            ]
            samples = {name: [] for name, _ in commands}
            for _ in range(repeats):
                for name, command in commands:
                    samples[name].append(measure(command, root, expected, root / "rss"))
            for name, values in samples.items():
                elapsed, memory = zip(*values)
                print(f"  {name}: median {statistics.median(elapsed):.4f} s, "
                      f"max RSS {max(memory)} KiB; "
                      f"samples [(s, KiB)]: {[(round(s, 4), kib) for s, kib in values]}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    fixtures = commands.add_parser("fixture")
    fixtures.add_argument("directory", type=Path)
    fixtures.add_argument("fixture", choices=["positive", "negative"])
    measure_cmd = commands.add_parser("measure")
    measure_cmd.add_argument("binary", type=Path)
    measure_cmd.add_argument("--repeats", type=int, default=5)
    measure_cmd.add_argument("--seed", type=int, default=52711)
    oracle = commands.add_parser("reference")
    oracle.add_argument("directory", type=Path)
    args = parser.parse_args()
    if args.action == "fixture":
        fixture(args.directory, args.fixture)
    elif args.action == "reference":
        sys.stdout.buffer.write(reference(args.directory))
    else:
        benchmark(args.binary, args.repeats, args.seed)


if __name__ == "__main__":
    main()

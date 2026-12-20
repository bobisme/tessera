"""CPU-only check of explicit batches at the Python training input boundary."""

import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "examples"))
from batched import Batched, T, read_batch_offsets, windows_from_offsets


def check(binary):
    fixture = ROOT / "tests" / "fixtures" / "random-windows.json"
    result = subprocess.check_output([binary, "random", "window-next", fixture], text=True)
    with TemporaryDirectory() as directory:
        path = Path(directory) / "batches.json"
        path.write_text(result)
        # Select the resumed suffix by absolute step.
        batches = read_batch_offsets(path, 100, 18, 2)
        for field in ("version", "generator", "offset"):
            invalid = json.loads(result)
            sampler = invalid["cursor"]["sampler"]
            if field == "offset":
                invalid["offsets"][-1][-1] = 100
            elif field == "version":
                sampler[field] = "windows/2"
            else:
                sampler["key"][field] = "unknown"
            path.write_text(json.dumps(invalid))
            try:
                read_batch_offsets(path, 100, 18, 2)
            except ValueError:
                continue
            raise AssertionError(f"accepted invalid {field}")

    train = list(range(100))
    for offsets, expected in zip(batches, [[12, 13, 18, 22], [0, 6, 5, 6]], strict=True):
        assert offsets == expected
        windows = windows_from_offsets(train, offsets)
        assert windows == [list(range(start, start + T + 1)) for start in expected]
        commands = []
        # Drive the real Python adapter without a model device.
        model = object.__new__(Batched)
        model.send = commands.append
        model.batch(windows)
        assert commands == [
            f"set {shift} " + " ".join(
                str(start + index + shift) for start in expected for index in range(T)
            )
            for shift in (0, 1)
        ]


if __name__ == "__main__":
    check(sys.argv[1])

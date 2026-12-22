"""Time the original per-key fold against its chunked form on the same rows.

Usage: speed.py TESSERA PROGRAM.tes DATA_DIR
Count 0 is the original, -1 only reads the input, and others are chunk counts.
"""

import hashlib
import json
import random
import resource
import statistics
import subprocess
import sys
import time
from pathlib import Path

COUNTS = (-1, 0, 1, 2, 4, 8, 16)
SIZES = ((3000, 13), (100000, 20), (100000, 20000), (1000000, 20))


def main():
    tessera, program, folder = sys.argv[1], sys.argv[2], Path(sys.argv[3])
    print("rows\tkeys\tchunks\twall_ms\tcpu_ms\tsame_answer", flush=True)
    for n, keys in SIZES:
        rng = random.Random(1)
        rows = [{"group": f"g{rng.randrange(keys)}", "value": rng.randint(-500, 500)} for _ in range(n)]
        files = {}
        for c in COUNTS:
            files[c] = folder / f"in_{n}_{keys}_{c}.json"
            files[c].write_text(json.dumps([rows, c]))
        wall, cpu, answer = {c: [] for c in COUNTS}, {c: [] for c in COUNTS}, {}
        for _ in range(3 if n == 1000000 else 5):  # Interleaved, so load drifts evenly.
            for c in COUNTS:
                before, begin = resource.getrusage(resource.RUSAGE_CHILDREN), time.perf_counter()
                done = subprocess.run([tessera, "run", program, str(files[c])], capture_output=True)
                wall[c].append(time.perf_counter() - begin)
                after = resource.getrusage(resource.RUSAGE_CHILDREN)
                cpu[c].append(after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime)
                if done.returncode:
                    raise SystemExit((done.stderr or done.stdout)[:500].decode())
                answer[c] = hashlib.md5(done.stdout).hexdigest()
        for c in COUNTS:
            same = "-" if c < 0 else answer[c] == answer[0]
            print(n, keys, c, round(statistics.median(wall[c]) * 1000), round(statistics.median(cpu[c]) * 1000), same, sep="\t", flush=True)


if __name__ == "__main__":
    main()

"""Local Lean session for trusted Tessera plan output. Requires StableTop.olean."""

import json
import os
import subprocess
from contextlib import contextmanager
from pathlib import Path


class Rejected(Exception):
    """The worker completed the request and reported Lean errors."""


@contextmanager
def worker(directory):
    """Yield a synchronous check function. A crash is never a verdict."""
    script = Path(__file__).with_name("Worker.lean").resolve()
    with subprocess.Popen(
        ["lean", "--run", str(script)],
        cwd=directory,
        env={**os.environ, "LEAN_PATH": str(directory)},
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
    ) as process:
        def check(source):
            process.stdin.write(json.dumps(source, ensure_ascii=False) + "\n")
            process.stdin.flush()
            line = process.stdout.readline()
            if not line:
                raise RuntimeError("Lean worker stopped without a verdict")
            reply = json.loads(line)
            if reply["ok"] is not True:
                raise Rejected("".join(reply["diagnostics"]))

        try:
            ready = process.stdout.readline()
            if ready != "ready\n":
                raise RuntimeError(f"worker failed to initialize: {ready}")
            yield check
        finally:
            process.stdin.close()
            if process.wait() != 0:
                raise RuntimeError(f"Lean worker exited with status {process.returncode}")

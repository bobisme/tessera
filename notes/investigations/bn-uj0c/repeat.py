"""Repeat both frozen binaries on another core, preserving earlier runs."""
import subprocess
import sys
from pathlib import Path


cpu = str(int(sys.argv[3]))
out = Path(__file__).with_name(sys.argv[4] + cpu)
out.mkdir()
for i in range(5):
    pair = [("before", sys.argv[1]), ("after", sys.argv[2])]
    for name, exe in pair[::(-1 if i % 2 else 1)]:
        command = ["taskset", "-c", cpu, exe]
        with (out / f"{name}{i + 1 if i else ''}.tsv").open("xb") as f:
            subprocess.run(command, stdout=f, check=True)
            history = subprocess.check_output([*command, "--history"])
            f.write(history.split(b"\n", 1)[1])

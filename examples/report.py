"""Run from the repository root after cargo build --release."""
import subprocess
from pathlib import Path

from session import request


def main():
    spec = Path("examples/specs/report.tes").read_text()
    with subprocess.Popen(
        ["target/release/tessera", "serve"], stdin=subprocess.PIPE, stdout=subprocess.PIPE
    ) as server:
        result = request(server, "tessera/program", spec=spec, maxSteps=2)
        while result["status"] == "paused":
            result = request(
                server, "tessera/program", job=result["job"], turn=result["turn"],
                action="continue",
            )
        if result["status"] != "done":
            raise RuntimeError(result)
        print(result["text"])
        search = result["optimization"]
        if search["status"] == "improved":
            print(f'\nVerified sharing: {search["before"]["nodes"]} → {search["after"]["nodes"]} operations')
        xs = [1, 2, 3, 4, 5]
        output = request(server, "tessera/run", revision=result["revision"], input=xs)
        print("Input:", xs)
        for name, value in output["fields"]:
            print(f"  {name}: {value}")


if __name__ == "__main__":
    main()

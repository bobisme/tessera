"""Re-run recorded requests and verify the full agent pilot transcripts."""

import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tessera", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="authoring-agent-replay-") as directory:
        for index in range(8):
            name = f"trial-{index}.jsonl"
            original = (HERE / name).read_bytes()
            rows = [json.loads(line) for line in original.splitlines()]
            metadata = rows[-1]
            summary = metadata["metadata"]
            arm = ("source", "pipeline", "glyph", "graph")[index % 4]
            task = ("quota", "direction")[index // 4]
            if (summary["arm"], summary["task"]) != (arm, task):
                raise ValueError(f"{name}: unexpected trial assignment")
            requests = "".join(row["text"] + "\n" for row in rows if row.get("kind") == "request")
            output = Path(directory) / name
            subprocess.run(
                [sys.executable, HERE.parent / "matched.py", args.tessera.resolve(),
                 "--kind", "agent", "--arm", arm, "--task", task,
                 "--seed", str(metadata["judgeSeed"]), "--log", output],
                input=requests, text=True, check=True, stdout=subprocess.DEVNULL, timeout=45,
            )
            if output.read_bytes() != original:
                raise ValueError(f"{name}: transcript differs from the recorded trial")
            print(f"{name}: exact replay; {summary['totalVisibleTokens']} visible tokens")


if __name__ == "__main__":
    main()

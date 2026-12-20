"""Resolve the median boundary with an example, then run the certified result."""
import subprocess
from pathlib import Path

from session import request


def main():
    spec = Path("examples/specs/median.tes").read_text()
    print(spec)
    with subprocess.Popen(
        ["target/release/tessera", "serve"], stdin=subprocess.PIPE, stdout=subprocess.PIPE
    ) as server:
        event = request(server, "tessera/program", spec=spec)
        while event["status"] in ("question", "approval", "paused"):
            decision = {"action": "continue"}
            if event["status"] == "question":
                choices = [str(a["output"][0]) for a in event["answers"]]
                print(f'For {event["input"]}, both {" and ".join(choices)} satisfy the properties.')
                choice = input("Which value should win? [Enter cancels] ").strip()
                decision = (
                    {"action": "answer", "output": [int(choice)]}
                    if choice in choices else {"action": "cancel"}
                )
            elif event["status"] == "approval":
                print("Proposed guarantee:", *event["additions"], sep="\n  ")
                accept = input("Accept and certify? [y/N] ").strip().lower() == "y"
                decision = {"action": "approve" if accept else "cancel"}
            event = request(
                server, "tessera/program", job=event["job"], turn=event["turn"], **decision
            )
        if event["status"] != "done":
            print(event.get("reason", event["status"]))
            return
        print(f'\n{event["evidence"]["checker"]} checked existence and uniqueness.')
        print(event["text"])
        for xs in ([8, 2, 6, 4], [8, 4, 4, 2], [8, 3, 6]):
            result = request(server, "tessera/run", revision=event["revision"], input=xs)
            print(f'{xs} → {result["fields"][0][1]}')


if __name__ == "__main__":
    main()

"""Run from the repository root after cargo build --release."""
import subprocess
from pathlib import Path

from session import request


def decide(event):
    status = event["status"]
    if status == "paused":
        print("Resuming:", event["next"])
        return {"action": "continue"}
    if status == "question":
        print(f'\nFor {event["input"]}, what should {event["field"]} contain?')
        answers = event["answers"]
        for i, answer in enumerate(answers, 1):
            print(f'  {i}. {answer["output"]}')
        choice = input("Choose a number or press Enter to cancel: ").strip()
        if choice in {str(i) for i in range(1, len(answers) + 1)}:
            return {"action": "answer", "output": answers[int(choice) - 1]["output"]}
    if status == "approval":
        print("\nProposed additions:", *event["additions"], sep="\n  ")
        if input("Accept, certify and optimize? [y/N] ").strip().lower() == "y":
            return {"action": "approve"}
    return {"action": "cancel"}


def main():
    spec = Path("examples/specs/shortlist.tes").read_text()
    print("Starting specification:\n", spec.rstrip(), sep="")
    with subprocess.Popen(
        ["target/release/tessera", "serve"], stdin=subprocess.PIPE, stdout=subprocess.PIPE
    ) as server:
        event = request(
            server, "tessera/program", spec=spec, maxCandidates=8, export=True
        )
        while event["status"] in ("question", "approval", "paused"):
            event = request(
                server, "tessera/program", job=event["job"], turn=event["turn"],
                **decide(event),
            )
        if event["status"] != "done":
            print(event.get("reason", event["status"]))
            return

        print(f'\nCertified revision {event["revision"]} · {event["evidence"]["checker"]}')
        print(event["text"])
        search = event["optimization"]
        if search["status"] == "improved":
            print("\nVerified equivalent plan")
            for label, key in [("Full rankings", "fullRankings"), ("Bounded entries", "boundedEntries")]:
                print(f'  {label}: {search["before"][key]} → {search["after"][key]}')
        else:
            print("\nKept the certified baseline. No cheaper verified plan was found.")
        xs = [8, 2, 9, 3, 6, 7, 1, 8, 2, 8]
        result = request(server, "tessera/run", revision=event["revision"], input=xs)
        print("\nInput:", xs)
        for name, values in result["fields"]:
            print(f"  {name}: {values}")


if __name__ == "__main__":
    main()

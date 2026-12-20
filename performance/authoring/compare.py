"""Replay and compare matched human and agent authoring logs as JSON."""

import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile

from matched import ARMS, MAX_ACTIONS, MAX_SUBMISSIONS, START, TASKS

HARNESS = Path(__file__).with_name("matched.py").resolve()
SNAPSHOT = hashlib.sha256(START.encode()).hexdigest()
TOKENIZER = "tiktoken 0.12.0/o200k_base"


def verify_trial(binary, path, kind, seed):
    original = path.read_bytes()
    rows = [json.loads(line) for line in original.splitlines()]
    if not rows or not isinstance(rows[-1], dict) or "metadata" not in rows[-1]:
        raise ValueError("missing trial footer (incomplete transcript)")
    footer = rows[-1]
    summary = footer["metadata"]
    if summary["mode"] != kind:
        raise ValueError(f"expected {kind} trial, got {summary['mode']!r}")
    arm, task = summary["arm"], summary["task"]
    if arm not in ARMS or task not in TASKS:
        raise ValueError(f"unknown arm or task: {arm!r}, {task!r}")
    if footer["snapshot"] != SNAPSHOT:
        raise ValueError("starter source snapshot mismatch")
    if footer["judgeSeed"] != seed or footer["tokenizer"] != TOKENIZER:
        raise ValueError("judge seed or tokenizer mismatch")

    # The same harness checks the context (including task and representation),
    # scores the requests, and recomputes all footer metrics.
    requests = "".join(row["text"] + "\n" for row in rows[:-1] if row.get("kind") == "request")
    with tempfile.TemporaryDirectory(prefix="tessera-authoring-") as scratch:
        output = Path(scratch) / "replayed.jsonl"
        subprocess.run(
            [sys.executable, HARNESS, binary, "--kind", kind, "--arm", arm,
             "--task", task, "--seed", str(seed), "--log", output],
            input=requests.encode("utf-8"), stdout=subprocess.DEVNULL, check=True, timeout=45,
        )
        if output.read_bytes() != original:
            raise ValueError("transcript mismatch on replay (context, replies, or metrics)")
    return summary


def describe_trial(path, summary):
    submissions = len(summary["attempts"])
    if summary["passed"]:
        end = "passed"
    elif submissions == MAX_SUBMISSIONS:
        end = "submission-limit"
    elif summary["calls"] == MAX_ACTIONS:
        end = "action-limit"
    else:
        end = "early-eof"
    return {
        **summary,
        "log": str(path),
        "end": end,
        "partial": end == "early-eof",
        "firstPass": summary["firstPass"] if submissions else None,
    }


def compare(binary, human_logs, agent_logs, seed):
    cohorts = {(task, arm): {"human": [], "agent": []} for task in TASKS for arm in ARMS}
    seen = set()
    for kind, paths in (("human", human_logs), ("agent", agent_logs)):
        for path in sorted(paths):
            try:
                resolved = path.resolve()
                if resolved in seen:
                    raise ValueError("duplicate input log")
                seen.add(resolved)
                summary = verify_trial(binary, path, kind, seed)
            except (OSError, ValueError, KeyError, TypeError, AttributeError,
                    subprocess.SubprocessError) as error:
                raise ValueError(f"{path}: {error}") from error
            cohorts[summary["task"], summary["arm"]][kind].append(describe_trial(path, summary))

    cells = []
    for (task, arm), participants in cohorts.items():
        groups = {}
        for kind, trials in participants.items():
            groups[kind] = {
                "starts": len(trials),
                "partial": sum(trial["partial"] for trial in trials),
                "noSubmission": sum(trial["firstPass"] is None for trial in trials),
                "firstSubmissionFailures": sum(trial["firstPass"] is False for trial in trials),
                "firstSubmissionPasses": sum(trial["firstPass"] is True for trial in trials),
                "trials": trials,
            }
        cells.append({
            "task": task,
            "arm": arm,
            "missingInputs": [kind for kind, trials in participants.items() if not trials],
            **groups,
        })
    return {
        "snapshot": SNAPSHOT,
        "judgeSeed": seed,
        "tokenizer": TOKENIZER,
        "missingInputs": [kind for kind, paths in (("human", human_logs), ("agent", agent_logs))
                          if not paths],
        "cells": cells,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tessera", type=Path, help="same Tessera executable used for the trials")
    parser.add_argument("--human", nargs="+", action="extend", type=Path, default=[],
                        help="genuine human participant JSONL logs")
    parser.add_argument("--agent", nargs="+", action="extend", type=Path, default=[],
                        help="genuine agent participant JSONL logs")
    parser.add_argument("--seed", type=int, default=2903, help="judge seed shared by all trials")
    args = parser.parse_args()
    try:
        report = compare(args.tessera.resolve(), args.human, args.agent, args.seed)
    except ValueError as error:
        parser.exit(1, f"{parser.prog}: {error}\n")
    print(json.dumps(report, indent=2, ensure_ascii=False))


if __name__ == "__main__":
    main()

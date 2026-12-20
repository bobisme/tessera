"""Run a matched source/view authoring task, or replay the scripted controls."""

import argparse
from collections import Counter
from contextlib import nullcontext
import hashlib
import json
import math
from pathlib import Path
import random
import subprocess
import sys

import tiktoken

START = (Path(__file__).resolve().parent / "fixtures/ranking.tes").read_text(encoding="utf-8")
ARMS = ("source", "pipeline", "glyph", "graph")
TASKS = {
    "quota": (
        "Use two keys instead of three for most. Leave least unchanged.",
        "keysByCount(desc) → take 3", "keysByCount(desc) → take 2",
    ),
    "direction": (
        "Rank least by descending instead of ascending frequency. Keep both quotas and most unchanged.",
        "keysByCount(asc)  → take 3", "keysByCount(desc)  → take 3",
    ),
}
PUBLIC_INPUT = [3, 5, 3, 7, 3, 5, 11]
MAX_ACTIONS = 16
MAX_SUBMISSIONS = 3


def wire(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"))


class Rpc:
    def __init__(self, process):
        self.process = process
        self.calls = Counter()
        self.replies = Counter()

    def call(self, method, category="workflow", **params):
        self.calls[category] += 1
        payload = wire({
            "jsonrpc": "2.0", "id": sum(self.calls.values()),
            "method": f"tessera/{method}", "params": params,
        }).encode("utf-8")
        self.process.stdin.write(f"Content-Length: {len(payload)}\r\n\r\n".encode() + payload)
        self.process.stdin.flush()
        header = self.process.stdout.readline()
        if not header.startswith(b"Content-Length:") or self.process.stdout.readline() != b"\r\n":
            raise RuntimeError(f"invalid Tessera reply: {header!r}")
        length = int(header.split(b":", 1)[1])
        reply = json.loads(self.process.stdout.read(length))
        self.replies[category] += 1
        if "error" in reply:
            return {"error": reply["error"]}
        return reply["result"]


class Tape:
    def __init__(self, stream):
        self.stream = stream
        self.encoding = tiktoken.get_encoding("o200k_base")
        self.tokens = Counter()
        self.messages = Counter()

    def count(self, text):
        return len(self.encoding.encode_ordinary(text))

    def keep(self, kind, text):
        tokens = self.count(text)
        self.tokens[kind] += tokens
        self.messages[kind] += 1
        if self.stream is not None:
            print(wire({"kind": kind, "tokens": tokens, "text": text}), file=self.stream, flush=True)


def test_inputs(seed):
    yield PUBLIC_INPUT
    yield from ([], [3], [3, 5], [3, 5, 7], [7, 5, 3], [-2, 1, 0, -2],
                [9, 4, 2, 9, 9, 4, 8, 7], [2, 2, 1, 1, 3, 3, 4])
    rng = random.Random(seed)
    for _ in range(24):
        yield [rng.randrange(-7, 12) for _ in range(rng.randrange(25))]


def oracle(task, values):
    counts = Counter(values)
    if len(counts) < 3:
        return None  # An unchanged strict branch still requires three keys.
    most = sorted(counts, key=lambda k: -counts[k])
    least = sorted(counts, key=counts.get) if task == "quota" else most
    quota = 2 if task == "quota" else 3
    return [["most", math.prod(most[:quota])], ["least", math.prod(least[:3])]]


class Trial:
    def __init__(self, rpc, tape, arm, task, seed):
        self.rpc = rpc
        self.tape = tape
        self.arm = arm
        self.task = task
        self.seed = seed
        self.text = START
        self.revision = rpc.call("open", category="setup", text=self.text)["revision"]
        self.rendered = None
        self.review = None
        self.attempts = []
        self.failures = Counter()
        self.navigation = Counter()
        self.repair_actions = 0
        self.done = False

    def call(self, method, **params):
        return self.rpc.call(method, revision=self.revision, **params)

    def initial(self):
        # Start each arm with its requested representation. The raw view
        # dictionary is part of context, including source navigation metadata.
        commands = {"sample": {"input": PUBLIC_INPUT}, "submit": {}}
        if self.arm == "source":
            representation = self.text
            commands["edit"] = {"text": "<full edited source>"}
        else:
            self.rendered = self.rpc.call("view", category="setup", revision=self.revision,
                                          view=self.arm)
            representation = self.rendered
            commands.update({
                "view": {}, "source": {}, "edit": {"text": "<full edited source>"},
                "prepare": {"operation": "<numeric operation ID>", "value": "<integer or asc/desc>"},
                "apply": {"review": "<review ID from prepare>"},
            })
        return {
            "task": TASKS[self.task][0] + " Preserve comments, bindings, and other source bytes.",
            "arm": self.arm, "initial": representation, "publicInput": PUBLIC_INPUT,
            "actions": commands, "actionLimit": MAX_ACTIONS, "submissionLimit": MAX_SUBMISSIONS,
        }

    def record_edit(self, result, text):
        if "error" not in result:
            self.revision = result["revision"]
            self.text = text
            self.rendered = None
            self.review = None
        return result

    def grade(self):
        failures = 0
        for values in test_inputs(self.seed):
            expected = oracle(self.task, values)
            if expected is None:
                previous = self.rpc.call("run", category="judge", revision=1, input=values)
                # The requested quota can change the first failing operation
                # on two keys. Judge only the expected failure class here.
                if previous.get("error", {}).get("data", {}).get("class") != "bounds":
                    raise RuntimeError(f"starter snapshot did not fail with bounds: {previous}")
            actual = self.rpc.call("run", category="judge", revision=self.revision, input=values)
            if expected is None:
                passed = actual.get("error", {}).get("data", {}).get("class") == "bounds"
            else:
                passed = actual.get("fields") == expected
            failures += not passed
        _, old, new = TASKS[self.task]
        preserved = self.text == START.replace(old, new, 1)
        return {"passed": failures == 0 and preserved, "caseFailures": failures,
                "exactEdit": preserved}

    def action(self, action, params):
        if action in ("view", "source"):
            self.navigation[action] += 1
        match action:
            case "source" if self.arm != "source":
                return {"text": self.text}
            case "view" if self.arm != "source":
                self.rendered = self.call("view", view=self.arm)
                return self.rendered
            case "edit":
                return self.record_edit(self.call("edit", **params), params["text"])
            case "sample":
                return self.call("run", **params, inspect=True)
            case "prepare" if self.rendered and "error" not in self.rendered:
                self.review = self.call("prepareViewEdit", snapshot=self.rendered["snapshot"],
                                        inputs=[PUBLIC_INPUT], **params)
                return self.review
            case "apply" if self.review and "patch" in self.review:
                patch = self.review["patch"]
                text = self.text.encode("utf-8")
                bounds = patch["bytes"]
                proposed = text[:bounds["start"]] + patch["after"].encode() + text[bounds["end"]:]
                return self.record_edit(self.call("applyViewEdit", **params), proposed.decode())
            case "submit":
                score = self.grade()
                self.attempts.append(score)
                self.done = score["passed"] or len(self.attempts) == MAX_SUBMISSIONS
                return score
            case _:
                return {"error": "Action unavailable in this state."}

    def send(self, text):
        self.tape.keep("request", text)
        name = "malformed"
        try:
            message = json.loads(text)
            if not isinstance(message, dict) or not isinstance(message.get("action"), str):
                raise ValueError("Expected an object with a string action.")
            name = message["action"]
            if name != "submit" and self.attempts and not self.attempts[-1]["passed"]:
                self.repair_actions += 1
            result = self.action(name, {k: v for k, v in message.items() if k != "action"})
        except (TypeError, ValueError, KeyError) as error:
            result = {"error": str(error)}
        if "error" in result:
            self.failures[name] += 1
        self.tape.keep("reply", wire(result))
        return result

    def summary(self):
        return {
            "firstPass": bool(self.attempts and self.attempts[0]["passed"]),
            "passed": any(attempt["passed"] for attempt in self.attempts),
            "repairActions": self.repair_actions,
            "resubmissions": max(0, len(self.attempts) - 1),
            "attempts": self.attempts, "errorsByAction": dict(self.failures),
            "navigation": dict(self.navigation),
            "calls": self.tape.messages["request"], "replies": self.tape.messages["reply"],
            "rpcCalls": dict(self.rpc.calls), "rpcReplies": dict(self.rpc.replies),
            "initialSourceTokens": self.tape.count(START), "finalSourceTokens": self.tape.count(self.text),
            "tokens": dict(self.tape.tokens), "totalVisibleTokens": sum(self.tape.tokens.values()),
        }


def scripted(trial, repair):
    def send(action, **params):
        return trial.send(wire({"action": action, **params}))

    _, old, new = TASKS[trial.task]
    if repair:
        if trial.arm != "source":
            send("source")  # Measure one explicit source navigation.
        bad = send("submit")
        if bad["passed"] or bad["caseFailures"] == 0:
            raise RuntimeError(f"judge accepted unchanged behavior: {bad}")
    if trial.arm == "source":
        send("edit", text=START.replace(old, new, 1))
    else:
        rows = trial.rendered["rows"]
        # IDs are derived from the ordered take/rank slots in this frozen
        # fixture. Recognize the slots uniformly across the three views.
        slot = "%3 " if trial.task == "quota" else "%5 "
        operation, = [row["operation"] for row in rows if row["text"].startswith(slot)]
        prepared = send("prepare", operation=operation,
                        value=2 if trial.task == "quota" else "desc")
        send("apply", review=prepared["review"])
    if not send("submit")["passed"]:
        raise RuntimeError("scripted change failed")


def run(binary, stream, arm, task, seed, label, repair=None):
    with subprocess.Popen([binary, "serve"], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as process:
        tape = Tape(stream)
        trial = Trial(Rpc(process), tape, arm, task, seed)
        context = wire(trial.initial())
        tape.keep("context", context)
        if repair is None:
            print(context, flush=True)
            for raw in sys.stdin:
                print(wire(trial.send(raw.removesuffix("\n"))), flush=True)
                if trial.done or tape.messages["request"] == MAX_ACTIONS:
                    break
        else:
            scripted(trial, repair)
        summary = {"mode": label, "arm": arm, "task": task, **trial.summary()}
        print(wire(summary), flush=True)
        if stream:
            print(wire({"metadata": summary, "judgeSeed": seed,
                        "snapshot": hashlib.sha256(START.encode()).hexdigest(),
                        "tokenizer": "tiktoken 0.12.0/o200k_base"}), file=stream)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tessera", type=Path)
    parser.add_argument("--arm", choices=ARMS)
    parser.add_argument("--task", choices=TASKS)
    parser.add_argument("--kind", choices=("human", "agent"),
                        help="declare the participant type for an interactive trial")
    parser.add_argument("--seed", type=int, default=2903)
    parser.add_argument("--log", type=Path, help="create a JSONL transcript at a fresh path")
    args = parser.parse_args()
    if tiktoken.__version__ != "0.12.0":
        parser.error("install tiktoken==0.12.0")
    if args.kind and not (args.arm and args.task and args.log):
        parser.error("interactive trials require --kind, --arm, --task and --log")
    if (args.arm or args.task or args.log) and not args.kind:
        parser.error("without --kind, run the full scripted matrix without --arm, --task or --log")
    binary = args.tessera.resolve()
    with args.log.open("x", encoding="utf-8") if args.log else nullcontext(None) as stream:
        if args.kind:
            run(binary, stream, args.arm, args.task, args.seed, args.kind)
        else:
            for task in TASKS:
                for arm in ARMS:
                    for repair in (False, True):
                        label = "scripted-repair" if repair else "scripted-direct"
                        run(binary, None, arm, task, args.seed, label, repair)


if __name__ == "__main__":
    main()

"""Measure the current CLI and editor repair surfaces on the frozen tasks."""

import argparse
from collections import Counter
from contextlib import ExitStack
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile

from run import (
    LIB, MAIN, TASKS, TOKENIZER, Tape, Trial, Views, scripted_edits, tiktoken, wire,
)

ARMS = ("cli", "editor")
SEED = 2903
CONTEXT_BYTES = 1200


class DeltaViews(Views):
    """The editor retains one base per connection, for one document at a time."""

    def __init__(self, process):
        super().__init__(process)
        self.base = None

    def exchange(self, method, params, notify=False):
        if method == "tessera/view":
            params = params.copy()
            uri = params["uri"]
            if self.base and self.base[0] == uri:
                params["base"] = self.base[1]
            result = super().exchange("tessera/viewDelta", params)
            if "handle" in result:
                self.base = (uri, result["handle"])
            return result
        return super().exchange(method, params, notify)


class InterfaceTrial(Trial):
    def __init__(self, *args):
        super().__init__(*args)
        self.action_tokens = Counter()
        self.action_calls = Counter()

    def representation(self, path, category):
        if self.views is None:
            return super().representation(path, category)
        self.backend[f"viewDelta:{category}"] += 1
        result = self.views.render(path, self.files[path], "graph")
        if "error" in result:
            self.view_status[f"{category}:fallback"] += 1
            return {"source": self.files[path], "viewUnavailable": result["error"]}
        kind = "patch" if "patch" in result else "full"
        self.view_status[f"{category}:{kind}"] += 1
        return {"view": result}

    def context(self, category):
        self.backend[f"context:{category}"] += 1
        result = subprocess.run(
            [self.binary, "context", "report", "main", "--budget", str(CONTEXT_BYTES)],
            cwd=self.directory, env={**os.environ, "TESSERA_WORKER": "local"},
            text=True, capture_output=True, timeout=20,
        )
        if result.returncode:
            self.view_status[f"{category}:context-error"] += 1
            return {"error": result.stderr.replace(f"{self.directory}/", "").strip()}
        self.view_status[f"{category}:context"] += 1
        return {"context": json.loads(result.stdout)}

    def initial(self):
        context = super().initial()
        if self.views is None:
            context["entryContext"] = self.context("cold")
            context["actions"]["context"] = {}
        else:
            context["viewProtocol"] = (
                "Graph view replies carry a full view or a replace-only JSON patch against "
                "the prior base handle. Source is shown if the endpoint cannot render. "
                "The source action always returns the current buffer."
            )
        return context

    def action(self, action, params):
        if action == "context" and self.views is None:
            self.parameters(params)
            self.navigation[action] += 1
            return self.context("warm")
        return super().action(action, params)

    def send(self, text):
        before = sum(self.tape.tokens.values())
        reply = super().send(text)
        after = sum(self.tape.tokens.values())
        try:
            message = json.loads(text)
        except (ValueError, RecursionError):
            message = None
        action = message.get("action") if isinstance(message, dict) else None
        if not isinstance(action, str):
            action = "malformed"
        self.action_tokens[action] += after - before
        self.action_calls[action] += 1
        return reply

    def summary(self, mode):
        return {
            **super().summary(mode),
            "tokensByAction": dict(self.action_tokens),
            "callsByAction": dict(self.action_calls),
        }


def run(binary, digest, task, arm, requests, mode="agent", directory=None):
    stream = io.StringIO()
    with ExitStack() as stack:
        if directory is None:
            directory = Path(stack.enter_context(tempfile.TemporaryDirectory(
                prefix="interface-repair-"
            )))
        views = None
        if arm == "editor":
            process = stack.enter_context(subprocess.Popen(
                [binary, "lsp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            ))
            views = DeltaViews(process)
        tape = Tape(stream)
        trial = InterfaceTrial(binary, directory, tape, task, arm, SEED, views)
        tape.keep("context", wire(trial.initial()))
        if mode == "control":
            requests = [wire({"action": "submit"})]
            if arm == "editor":
                requests += [wire({"action": "view", "path": LIB})]
            requests += [
                wire({"action": "edit", "files": scripted_edits(task, trial.original)}),
                wire({"action": "submit"}),
            ]
        for request in requests:
            if trial.end():
                raise ValueError("request after terminal result")
            trial.send(request)
        summary = trial.summary(mode)
        snapshot = hashlib.sha256(wire(trial.original).encode()).hexdigest()
        print(wire({"metadata": summary, "judgeSeed": SEED, "snapshot": snapshot,
                    "binary": digest, "tokenizer": TOKENIZER}), file=stream)
    return stream.getvalue(), summary


def requests(rows):
    return [row["text"] for row in rows[:-1] if row["kind"] == "request"]


def cli_directory(rows):
    # Context cursors and failure IDs bind the absolute source location.
    # Recreate the same private location when reconstructing the CLI exchange.
    root = Path(tempfile.gettempdir()).resolve()
    if not rows:
        return Path(tempfile.mkdtemp(prefix="interface-repair-", dir=root))
    context = json.loads(rows[0]["text"])["entryContext"]["context"]
    anchor = Path(context["items"][0]["anchor"]["file"])
    relative = anchor.relative_to(root)
    directory = root / relative.parts[0]
    if (Path(*relative.parts[1:]) != Path(MAIN)
            or not directory.name.startswith("interface-repair-") or directory.is_symlink()):
        raise ValueError("context anchor is outside its private trial directory")
    directory.mkdir(exist_ok=True)
    return directory


def relay(binary, digest, task, arm, log, request):
    past = []
    if log.exists():
        past = [json.loads(line) for line in log.read_text().splitlines()]
        if request is None:
            raise ValueError("already started; send one request")
        if past[-1]["metadata"]["end"] != "early-eof":
            raise ValueError("trial has ended")
    elif request is not None:
        raise ValueError("get the initial context first")
    directory = cli_directory(past) if arm == "cli" else None
    transcript, summary = run(
        binary, digest, task, arm, requests(past) + ([] if request is None else [request]),
        directory=directory,
    )
    rows = [json.loads(line) for line in transcript.splitlines()]
    if past and rows[:-3] != past[:-1]:
        raise ValueError("previous exchanges changed during relay replay")
    pending = log.with_suffix(".pending")
    pending.write_text(transcript, encoding="utf-8")
    pending.replace(log)
    print(rows[-2]["text"])
    if summary["end"] != "early-eof":
        print(summary["end"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    commands = parser.add_subparsers(dest="command", required=True)
    exchange = commands.add_parser("relay")
    exchange.add_argument("task", choices=TASKS)
    exchange.add_argument("arm", choices=ARMS)
    exchange.add_argument("log", type=Path)
    exchange.add_argument("request", nargs="?")
    commands.add_parser("controls")
    replay = commands.add_parser("replay")
    replay.add_argument("logs", nargs="+", type=Path)
    args = parser.parse_args()
    if tiktoken.__version__ != "0.12.0":
        parser.error("install tiktoken==0.12.0")
    binary = args.binary.resolve()
    with binary.open("rb") as executable:
        digest = hashlib.file_digest(executable, "sha256").hexdigest()
    if args.command == "relay":
        relay(binary, digest, args.task, args.arm, args.log, args.request)
    elif args.command == "controls":
        for task in TASKS:
            for arm in ARMS:
                _, summary = run(binary, digest, task, arm, [], "control")
                print(wire(summary))
                if summary["firstPass"] is not False or not summary["passed"]:
                    parser.error(f"{task}/{arm}: expected starter rejection and repair pass")
    else:
        for log in args.logs:
            original = log.read_bytes()
            rows = [json.loads(line) for line in original.splitlines()]
            meta = rows[-1]["metadata"]
            directory = cli_directory(rows) if meta["arm"] == "cli" else None
            transcript, summary = run(
                binary, digest, meta["task"], meta["arm"], requests(rows), directory=directory,
            )
            if transcript.encode() != original:
                parser.error(f"{log}: transcript mismatch")
            print(wire(summary))


if __name__ == "__main__":
    main()

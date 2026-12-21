"""Run, control, or replay the matched multi-package Tessera repair benchmark."""

import argparse
from collections import Counter
from contextlib import ExitStack
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from matched import ARMS, Tape, wire
import tiktoken

from judge import EDITS, LIB, MAIN, PUBLIC, TASKS, fixture, grade, scripted_edits

TOKENIZER = "tiktoken 0.12.0/o200k_base"
MAX_ACTIONS = 24
MAX_SUBMISSIONS = 3
MAX_TOKENS = 32_000
MAX_EDIT_BYTES = 8192


class Views:
    """Use the editor's real single-document view endpoint with virtual URIs."""

    def __init__(self, process):
        self.process = process
        self.serial = 0
        self.versions = {}
        self.exchange("initialize", {})

    def exchange(self, method, params, notify=False):
        message = {"jsonrpc": "2.0", "method": method, "params": params}
        if not notify:
            self.serial += 1
            message["id"] = self.serial
        payload = wire(message).encode()
        self.process.stdin.write(f"Content-Length: {len(payload)}\r\n\r\n".encode() + payload)
        self.process.stdin.flush()
        header = self.process.stdout.readline()
        if not header.startswith(b"Content-Length:") or self.process.stdout.readline() != b"\r\n":
            raise RuntimeError(f"unexpected LSP frame: {header!r}")
        reply = json.loads(self.process.stdout.read(int(header.split(b":", 1)[1])))
        if notify:
            if reply.get("method") != "textDocument/publishDiagnostics":
                raise RuntimeError(f"expected document diagnostics: {reply}")
            return None
        if reply.get("id") != self.serial:
            raise RuntimeError(f"unexpected LSP response: {reply}")
        return {"error": reply["error"]} if "error" in reply else reply["result"]

    def render(self, path, text, arm):
        uri = f"untitled:{path}"
        if path not in self.versions:
            version = 1
            self.exchange("textDocument/didOpen", {
                "textDocument": {"uri": uri, "version": version, "text": text},
            }, notify=True)
        else:
            old_version, old_text = self.versions[path]
            version = old_version
            if text != old_text:
                version += 1
                self.exchange("textDocument/didChange", {
                    "textDocument": {"uri": uri, "version": version},
                    "contentChanges": [{"text": text}],
                }, notify=True)
        self.versions[path] = (version, text)
        return self.exchange("tessera/view", {"uri": uri, "version": version, "view": arm})


class Trial:
    def __init__(self, binary, directory, tape, task, arm, seed, views):
        self.binary = binary
        self.directory = directory
        self.tape = tape
        self.task = task
        self.arm = arm
        self.seed = seed
        self.views = views
        self.original = fixture(task, directory)
        self.files = self.original.copy()
        self.navigation = Counter()
        self.view_status = Counter()
        self.backend = Counter()
        self.errors = Counter()
        self.attempts = []
        self.repairs = 0
        self.warm_view_tokens = 0
        self.first_submission_tokens = None

    def representation(self, path, category):
        if not self.views:
            return {"source": self.files[path]}
        self.backend[f"view:{category}"] += 1
        view = self.views.render(path, self.files[path], self.arm)
        if "error" in view:
            self.view_status[f"{category}:fallback"] += 1
            return {"source": self.files[path], "viewUnavailable": view["error"]}
        self.view_status[f"{category}:rendered"] += 1
        return {"view": view}

    def initial(self):
        actions = {
            "source": {"path": "<listed path>"},
            "edit": {"files": {"<editable .tes path>": "<full replacement source>"}},
            "sample": {"case": "<example or empty; numerical also overflow>"},
            "check": {}, "submit": {},
        }
        if self.views:
            actions["view"] = {"path": "<listed .tes path>"}
        return {
            "instructions": "Repair this unfamiliar Tessera package through the following tool. "
                            "Send one JSON object per line with a top-level action and its arguments. "
                            "Submit to run the private judge; a pass ends the trial. "
                            "Keep comments, public names, and unrelated behavior. "
                            "Do not use other tools, files or prior knowledge of this benchmark.",
            "task": TASKS[self.task], "arm": self.arm,
            "entry": MAIN, "files": list(self.files), "editable": list(EDITS[self.task]),
            "initial": {path: self.representation(path, "cold") for path in (MAIN, LIB)},
            "publicExamples": {
                "example": PUBLIC[self.task], "empty": [],
                **({"overflow": [3e38] * 3} if self.task == "numerical" else {}),
            },
            "actions": actions,
            "limits": {"actions": MAX_ACTIONS, "submissions": MAX_SUBMISSIONS,
                       "visibleTokens": MAX_TOKENS, "editBytesPerFile": MAX_EDIT_BYTES},
        }

    def cli(self, command, values=None, category="agent", target=("report",)):
        self.backend[f"{command}:{category}"] += 1
        flags = ["--no-lean"] if command == "check" else ["--json"]
        result = subprocess.run(
            [self.binary, command, *target, *flags],
            cwd=self.directory, input=" ".join(map(str, values or ())),
            env={**os.environ, "TESSERA_WORKER": "local"},
            text=True, capture_output=True, timeout=20,
        )
        stdout = result.stdout.replace(f"{self.directory}/", "").strip()
        stderr = result.stderr.replace(f"{self.directory}/", "").strip()
        if result.returncode == 0:
            return {"output": stdout}
        if result.returncode != 1:
            raise RuntimeError(f"{command} exited {result.returncode}: {stderr}")
        try:
            failure = json.loads(stderr)
        except json.JSONDecodeError:
            failure = {"class": "diagnostic", "message": stderr or stdout}
        return {"error": failure}

    def edit(self, files):
        if (not isinstance(files, dict) or not files or
                any(path not in EDITS[self.task] or not isinstance(text, str)
                    or len(text.encode()) > MAX_EDIT_BYTES for path, text in files.items())):
            raise ValueError("Expected editable paths and replacement text within the byte limit.")
        for path, text in files.items():
            (self.directory / path).write_text(text, encoding="utf-8")
        self.files.update(files)
        return {"edited": sorted(files)}

    def action(self, action, params):
        match action:
            case "source" | "view":
                path, = self.parameters(params, "path")
                if not isinstance(path, str) or path not in self.files:
                    raise ValueError("Expected a listed path.")
                if action == "view" and (not self.views or not path.endswith(".tes")):
                    raise ValueError("No view available for this arm or path.")
                self.navigation[action] += 1
                contents = ({"source": self.files[path]} if action == "source"
                            else self.representation(path, "warm"))
                return {"path": path, **contents}
            case "edit":
                files, = self.parameters(params, "files")
                return self.edit(files)
            case "sample":
                case, = self.parameters(params, "case")
                examples = {"example": PUBLIC[self.task], "empty": []}
                if self.task == "numerical":
                    examples["overflow"] = [3e38] * 3
                if not isinstance(case, str) or case not in examples:
                    raise ValueError("Expected a named public example.")
                return self.cli("inspect", examples[case])
            case "check":
                self.parameters(params)
                return self.cli("check")
            case "submit":
                self.parameters(params)
                def judge_cli(command, values=None, **params):
                    return self.cli(command, values, "judge", **params)

                score = grade(self.task, self.seed, judge_cli, self.files)
                self.attempts.append(score)
                return score
            case _:
                raise ValueError("Unknown action.")

    @staticmethod
    def parameters(params, *names):
        if params.keys() != set(names):
            raise ValueError(f"Expected parameters: {', '.join(names) or '(none)'}.")
        return tuple(params[name] for name in names)

    def send(self, text):
        name = "malformed"
        self.tape.keep("request", text)
        attempts_before = len(self.attempts)
        try:
            message = json.loads(text)
            if not isinstance(message, dict) or not isinstance(message.get("action"), str):
                raise ValueError("Expected an object with a string action.")
            name = message.pop("action")
            result = self.action(name, message)
        except (ValueError, UnicodeError, RecursionError) as error:
            result = {"error": str(error)}
        if "error" in result:
            self.errors[name] += 1
        reply = wire(result)
        self.tape.keep("reply", reply)
        if name == "view":
            self.warm_view_tokens += self.tape.count(text) + self.tape.count(reply)
        if attempts_before and len(self.attempts) == attempts_before:
            self.repairs += 1
        if attempts_before == 0 and self.attempts:
            self.first_submission_tokens = sum(self.tape.tokens.values())
        return reply

    def end(self):
        if self.attempts and self.attempts[-1]["passed"]:
            return "passed"
        if len(self.attempts) >= MAX_SUBMISSIONS:
            return "submission-limit"
        if self.tape.messages["request"] >= MAX_ACTIONS:
            return "action-limit"
        if sum(self.tape.tokens.values()) >= MAX_TOKENS:
            return "token-limit"
        return None

    def summary(self, mode):
        tokens = sum(self.tape.tokens.values())
        return {
            "mode": mode, "task": self.task, "arm": self.arm, "end": self.end() or "early-eof",
            "passed": self.end() == "passed",
            "firstPass": self.attempts[0]["passed"] if self.attempts else None,
            "attempts": self.attempts, "resubmissions": max(0, len(self.attempts) - 1),
            "repairActions": self.repairs, "navigation": dict(self.navigation),
            "views": dict(self.view_status), "errorsByAction": dict(self.errors),
            "calls": self.tape.messages["request"], "replies": self.tape.messages["reply"],
            "backendCalls": dict(self.backend), "tokens": dict(self.tape.tokens),
            "totalVisibleTokens": tokens, "coldContextTokens": self.tape.tokens["context"],
            "warmExchangeTokens": tokens - self.tape.tokens["context"],
            "warmViewTokens": self.warm_view_tokens,
            "throughFirstSubmissionTokens": self.first_submission_tokens,
            "afterFirstSubmissionTokens": (tokens - self.first_submission_tokens
                                           if self.first_submission_tokens is not None else None),
        }


def controls(trial, mode):
    def send(action, **params):
        return json.loads(trial.send(wire({"action": action, **params})))

    expected_views = {}
    if trial.views:
        expected_views = ({"cold:fallback": 2} if trial.task == "numerical"
                          else {"cold:fallback": 1, "cold:rendered": 1})
    if trial.view_status != expected_views:
        raise RuntimeError(f"{trial.task}: unexpected starting view coverage: {trial.view_status}")

    if mode == "scripted-repair":
        if trial.views:
            send("view", path=LIB)
        else:
            send("source", path=LIB)
        rejected = send("submit")
        if rejected.get("passed") is not False:
            raise RuntimeError(f"{trial.task}: unchanged starter did not fail: {rejected}")
        send("sample", case="example")
    send("edit", files=scripted_edits(trial.task, trial.original))
    if send("submit").get("passed") is not True:
        raise RuntimeError(f"{trial.task}: scripted repair failed: {trial.attempts}")


def run(binary, digest, task, arm, seed, mode, stream=None, requests=None, emit=None):
    with ExitStack() as stack:
        directory = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="tessera-repair-")))
        views = None
        if arm != "source":
            process = stack.enter_context(subprocess.Popen(
                [binary, "lsp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            ))
            views = Views(process)
        tape = Tape(stream)
        trial = Trial(binary, directory, tape, task, arm, seed, views)
        context = wire(trial.initial())
        tape.keep("context", context)
        if mode == "agent":
            if emit is not None:
                emit(context)
            for raw in requests:
                reply = trial.send(raw.removesuffix("\n"))
                if emit is not None:
                    emit(reply)
                if trial.end():
                    break
        else:
            controls(trial, mode)
        summary = trial.summary(mode)
        if stream is not None:
            snapshot = hashlib.sha256(wire(trial.original).encode()).hexdigest()
            print(wire({"metadata": summary, "judgeSeed": seed, "snapshot": snapshot,
                        "binary": digest, "tokenizer": TOKENIZER}), file=stream, flush=True)
        return summary


def replay(binary, digest, seed, logs):
    cohorts = {(task, arm): [] for task in TASKS for arm in ARMS}
    seen = set()
    for path in logs:
        try:
            if path.resolve() in seen:
                raise ValueError("duplicate log")
            seen.add(path.resolve())
            original = path.read_bytes()
            rows = [json.loads(row) for row in original.splitlines()]
            if not rows or "metadata" not in rows[-1]:
                raise ValueError("missing transcript footer")
            metadata = rows[-1]["metadata"]
            task, arm = metadata["task"], metadata["arm"]
            if (task, arm) not in cohorts or metadata["mode"] != "agent":
                raise ValueError("expected a known agent trial")
            requests = [row["text"] for row in rows[:-1] if row["kind"] == "request"]
            stream = io.StringIO()
            summary = run(binary, digest, task, arm, seed, "agent", stream, requests)
            if stream.getvalue().encode() != original:
                raise ValueError("transcript mismatch (context, responses, or metadata)")
            cohorts[task, arm].append({"log": str(path), **summary})
        except (KeyError, TypeError, ValueError, OSError) as error:
            raise ValueError(f"{path}: {error}") from error
    return {
        "judgeSeed": seed, "binary": digest, "tokenizer": TOKENIZER,
        "cells": [{"task": task, "arm": arm, "starts": len(trials),
                   "missing": not trials, "passes": sum(trial["passed"] for trial in trials),
                   "noSubmission": sum(trial["firstPass"] is None for trial in trials),
                   "trials": trials} for (task, arm), trials in cohorts.items()],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tessera", type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--agent", action="store_true")
    mode.add_argument("--controls", action="store_true")
    mode.add_argument("--replay", type=Path, nargs="+", metavar="LOG")
    parser.add_argument("--task", choices=TASKS)
    parser.add_argument("--arm", choices=ARMS)
    parser.add_argument("--seed", type=int, default=2903)
    parser.add_argument("--log", type=Path)
    args = parser.parse_args()
    if tiktoken.__version__ != "0.12.0":
        parser.error("install tiktoken==0.12.0")
    if args.agent and not (args.task and args.arm and args.log):
        parser.error("agent mode needs --task, --arm and --log")
    if args.replay and (args.task or args.arm or args.log):
        parser.error("replay derives task and arm from the logs")
    if args.controls and args.log:
        parser.error("control results go to stdout")
    binary = args.tessera.resolve()
    with binary.open("rb") as executable:
        digest = hashlib.file_digest(executable, "sha256").hexdigest()

    def emit(line):
        print(line, flush=True)

    if args.agent:
        with args.log.open("x", encoding="utf-8") as stream:
            # stdout is the interactive exchange. The operator reads the summary from the log.
            run(binary, digest, args.task, args.arm, args.seed, "agent", stream, sys.stdin, emit)
    elif args.controls:
        for task in (args.task,) if args.task else TASKS:
            for arm in (args.arm,) if args.arm else ARMS:
                for label in ("scripted-direct", "scripted-repair"):
                    emit(wire(run(binary, digest, task, arm, args.seed, label)))
    else:
        try:
            print(json.dumps(replay(binary, digest, args.seed, args.replay), indent=2))
        except ValueError as error:
            parser.exit(1, f"{parser.prog}: {error}\n")


if __name__ == "__main__":
    main()

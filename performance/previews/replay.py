"""Replay a fixed public session through the actual Tessera LSP over pipes."""

import argparse
import json
import platform
import statistics
import subprocess
import tempfile
from pathlib import Path
from time import perf_counter_ns

FIXTURE = Path(__file__).with_name("session.json")


class Client:
    def __init__(self, binary):
        self.process = subprocess.Popen(
            [binary, "lsp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE
        )
        self.sequence = 0

    def __enter__(self):
        self.request("initialize", {"capabilities": {}})
        self.send("initialized", {})
        return self

    def __exit__(self, *error):
        self.process.stdin.close()
        self.process.stdout.close()
        self.process.wait()

    def send(self, method, params, request_id=None):
        payload = {"jsonrpc": "2.0", "method": method, "params": params}
        if request_id is not None:
            payload["id"] = request_id
        body = json.dumps(payload, separators=(",", ":")).encode()
        self.process.stdin.write(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
        self.process.stdin.flush()

    def request(self, method, params):
        self.sequence += 1
        self.send(method, params, self.sequence)
        while True:
            header = self.process.stdout.readline()
            assert header.startswith(b"Content-Length: "), header
            assert self.process.stdout.readline() == b"\r\n"
            nbytes = int(header.split(b": ")[1])
            reply = json.loads(self.process.stdout.read(nbytes))
            if reply.get("id") == self.sequence:
                return reply
            assert reply["method"] == "textDocument/publishDiagnostics", reply


def inputs(spec):
    if isinstance(spec, list):
        return spec
    return list(range(1, spec["rangeEnd"] + 1)) * spec["repeat"] + spec["append"]


def replay(client, session, root, mode):
    result = []
    versions = {}
    last_snapshot = None
    arrays = {name: inputs(spec) for name, spec in session["inputs"].items()}

    def uri(name):
        return (root / name).as_uri()

    def open_buffer(name, source):
        versions[name] = 1
        client.send("textDocument/didOpen", {
            "textDocument": {"uri": uri(name), "version": 1, "text": source}
        })

    root.mkdir()
    for filename, source in session["files"].items():
        (root / filename).write_text(source, encoding="utf-8")

    for step in session["steps"]:
        started = perf_counter_ns()
        if not versions:
            open_buffer("main.tes", session["files"]["main.tes"])
        if name := step.get("edit"):
            if name in versions:
                versions[name] += 1
                client.send("textDocument/didChange", {
                    "textDocument": {"uri": uri(name), "version": versions[name]},
                    "contentChanges": [{"text": step["source"]}],
                })
            else:
                open_buffer(name, step["source"])
        if name := step.get("delete"):
            if versions.pop(name, None) is not None:
                client.send("textDocument/didClose", {"textDocument": {"uri": uri(name)}})
            (root / name).unlink()
            # Deliberately no watcher event: the request must read the live closure.
        if name := step.get("write"):
            (root / name).write_text(step["source"], encoding="utf-8")
        params = {
            "uri": uri("main.tes"), "version": versions["main.tes"],
            "mode": mode, "input": arrays[step["input"]],
        }
        reply = client.request("tessera/preview", params)
        turn_ns = perf_counter_ns() - started
        if step.get("error"):
            assert "result" not in reply and "leaf" in reply["error"]["message"], reply
            result.append((step["name"], reply["error"], None))
            continue
        assert "result" in reply, (step["name"], reply)
        actual = reply["result"]
        assert actual["document"] == {"uri": params["uri"], "version": params["version"]}
        assert (actual["snapshot"] == last_snapshot) == step.get("sameSnapshot", False), step
        observation = actual["outcome"]
        if "fields" in step:
            assert observation == {"fields": step["fields"]}, (step, observation)
        else:
            failure = observation["failure"]
            assert [failure["class"], failure["operation"]] == step["failure"], failure
            assert actual["reuse"]["retainedBytes"] == 0, actual
        reuse = actual["reuse"]
        if mode == "incremental" and "reuse" in step:
            assert reuse["reusedNodes"] == step["reuse"], (step, reuse)
        assert reuse["retainedBytes"] <= actual["retainedLimitBytes"], reuse
        if stale := step.get("stale"):
            stale_params = params | (
                {"version": params["version"] - 1} if stale == "version"
                else {"snapshot": last_snapshot}
            )
            denied = client.request("tessera/preview", stale_params)
            assert denied["error"]["code"] == -32801, denied
        last_snapshot = actual["snapshot"]
        result.append((step["name"], observation, [
            actual["timing"]["setupNs"], actual["timing"]["runNs"], turn_ns,
            reuse["retainedBytes"], reuse["reusedNodes"], reuse["invalidatedNodes"],
        ]))
    for name in reversed(versions):
        client.send("textDocument/didClose", {"textDocument": {"uri": uri(name)}})
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--rounds", type=int, default=21)
    args = parser.parse_args()
    if args.rounds < 1:
        parser.error("--rounds must be positive")
    sessions = json.loads(FIXTURE.read_text(encoding="utf-8"))
    modes = ("full", "incremental")
    samples = {}
    for round_index in range(args.rounds + 1):
        for session in sessions:
            with tempfile.TemporaryDirectory(prefix="preview-replay-") as temp:
                root = Path(temp) / "session"
                results = {}
                # Use identical source paths for exact comparison of failure spans.
                order = modes if round_index % 2 == 0 else reversed(modes)
                for mode in order:
                    with Client(args.binary.resolve()) as client:
                        results[mode] = replay(client, session, root, mode)
                        client.request("shutdown", None)
                        client.send("exit", None)
                    for path in root.iterdir():
                        path.unlink()
                    root.rmdir()
                for full, incremental in zip(*(results[mode] for mode in modes), strict=True):
                    assert full[:2] == incremental[:2], (full, incremental)
                    if round_index and full[2] is not None:
                        key = (session["name"], full[0])
                        samples.setdefault(key, []).append((full[2], incremental[2]))

    print(f"# {platform.platform()}; {args.rounds} paired rounds after one warm-up")
    print("# Compared exact ordered fields, full structured first failures, and missing-source errors.")
    print("# Stale document version and transitive source snapshot requests returned -32801.")
    print("session\tstep\tmode\tsetup_us\trun_us\tturn_us\tretained_B\treused_nodes\tinvalidated_nodes")
    for (session, step), pairs in samples.items():
        for mode, rows in zip(modes, zip(*pairs, strict=True), strict=True):
            setup, run, turn, retained, reused, invalidated = map(statistics.median, zip(*rows))
            print(f"{session}\t{step}\t{mode}\t{setup/1000:.3f}\t{run/1000:.3f}\t"
                  f"{turn/1000:.3f}\t{retained:g}\t{reused:g}\t{invalidated:g}")


if __name__ == "__main__":
    main()

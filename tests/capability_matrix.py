#!/usr/bin/env python3
"""Probe actual CLI entry points and LSP diagnostics; emit one JSON report."""

import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "tests/fixtures/backends"
POLICIES = {
    "type": ("host", "inferred types"),
    "interpreter": ("host", "default checked run"),
    "plan": ("host", "default explanation"),
    "check": ("host", "static, --no-lean"),
    "cpu_build": ("cpu", "build with the Rust backend"),
    "gpu_lowering": ("cuda-tree", "tree lowering through native build"),
    "editor": ("host", "LSP didOpen diagnostics"),
}


def invoke(command, stdin=b""):
    return subprocess.run(
        command, input=stdin, capture_output=True, cwd=ROOT, timeout=120,
        env={**os.environ, "NO_COLOR": "1"},
    )


def localized(text):
    return text.replace(str(ROOT) + "/", "").strip()


def response(status, **details):
    return {"status": status, **details}


def diagnose(text, *, failure=None, line=None):
    if line is None:
        match = re.search(r"\bline (\d+)|^[^\n]+?\.tes:(\d+):\d+:", text)
        line = int(match[1] or match[2]) if match else None
    return response("rejected", diagnostic=text, diagnostic_class=failure or "diagnostic",
                    line=line)


def cli(bin_path, args, stdin=b"", *, build=False):
    result = invoke([bin_path, *args], stdin)
    if result.returncode == 0:
        return response("accepted")
    stderr = localized(result.stderr.decode())
    stdout = localized(result.stdout.decode())
    if result.returncode != 1 or "panicked at" in stderr:
        return response("internal error", diagnostic=stderr or stdout, exit=result.returncode)
    failure = {}
    if "--json" in args:
        try:
            failure = json.loads(stderr)
        except json.JSONDecodeError:
            return response("internal error", diagnostic=stderr or stdout)
        stderr = failure["message"]
    kind = failure.get("class")
    if kind == "unsupported_target":
        return response("unsupported", diagnostic=stderr, diagnostic_class=kind)
    # Legacy commands do not always emit a structured unsupported_target.
    if stderr == "contracts are not supported for composite programs" or (
        args[0] == "check" and "indexed operations require a composite plan or scalar report" in stderr
    ):
        return response("unsupported", diagnostic=stderr, diagnostic_class="unsupported_fragment")
    if kind == "host_abort" or (build and re.search(r"(^error\[E\d+\]|^error:)", stderr, re.M)):
        return response("internal error", diagnostic=stderr, diagnostic_class=kind)
    span = failure.get("call") or failure.get("declaration") or {}
    return diagnose(stderr or stdout, failure=kind, line=span.get("line"))


def frame(message):
    body = json.dumps({"jsonrpc": "2.0", **message}).encode()
    return f"Content-Length: {len(body)}\r\n\r\n".encode() + body


def editor(bin_path, path):
    uri = (ROOT / path).as_uri()
    messages = [
        {"id": 1, "method": "initialize", "params": {}},
        {"method": "initialized", "params": {}},
        {"method": "textDocument/didOpen", "params": {"textDocument": {
            "uri": uri, "languageId": "tessera", "version": 1,
            "text": (ROOT / path).read_text(encoding="utf-8"),
        }}},
        {"id": 2, "method": "shutdown", "params": None},
        {"method": "exit"},
    ]
    result = invoke([bin_path, "lsp"], b"".join(map(frame, messages)))
    if result.returncode:
        return response("internal error", diagnostic=localized(result.stderr.decode()))
    stream = io.BytesIO(result.stdout)
    diagnostics = None
    try:
        while header := stream.readline():
            length = int(header.decode().removeprefix("Content-Length: "))
            while (header := stream.readline()) not in (b"\r\n", b"\n", b""):
                pass
            reply = json.loads(stream.read(length))
            if reply.get("error"):
                return response("internal error", diagnostic=str(reply["error"]))
            if reply.get("method") == "textDocument/publishDiagnostics":
                params = reply["params"]
                if params["uri"] == uri and params["version"] == 1:
                    diagnostics = params["diagnostics"]
    except (ValueError, KeyError) as error:
        return response("internal error", diagnostic=f"Invalid LSP response: {error}")
    if diagnostics is None:
        return response("internal error", diagnostic="No diagnostics published for document")
    errors = [d for d in diagnostics if d["severity"] == 1]
    if not errors:
        return response("accepted")
    first = errors[0]
    return diagnose(localized(first["message"]), line=1 + first["range"]["start"]["line"])


def expected(cell, expectation):
    if expectation is None:
        return None
    return (
        cell["status"] == "rejected"
        and cell["line"] == expectation["line"]
        and re.search(expectation["reason"], cell["diagnostic"]) is not None
    )


def probe(bin_path, fixture, work):
    path = fixture["source"]
    dims = ["--dims", fixture["dims"]] if "dims" in fixture else []
    interpreter_flags = fixture.get("interpreter_flags", [])
    stdin = fixture.get("input", "").encode()
    cmds = {
        "type": ["type", path],
        "interpreter": ["run", path, "-", *dims, *interpreter_flags, "--json"],
        "plan": ["plan", path],
        "check": ["check", path, "--no-lean"],
        "cpu_build": ["build", "--backend", "rust", path, "--target", "cpu", "-o", work / "cpu", "--json"],
        "gpu_lowering": ["build", path, "--target", "cuda-tree", "-o", work / "gpu", "--json"],
    }
    results = {}
    for tool, (target, policy) in POLICIES.items():
        if tool == "interpreter" and interpreter_flags:
            policy = "checked run " + " ".join(interpreter_flags)
        try:
            if tool == "editor":
                cell = editor(bin_path, path)
            else:
                cell = cli(bin_path, cmds[tool], stdin, build=tool in {"cpu_build", "gpu_lowering"})
        except (OSError, subprocess.TimeoutExpired) as error:
            cell = response("internal error", diagnostic=localized(str(error)))
        rejections = fixture.get("reject", {})
        expectation = rejections.get(tool, rejections.get("all"))
        if expectation is not None:
            cell["expected_rejection"] = expectation
            cell["matches_expectation"] = expected(cell, expectation)
        results[tool] = {"target": target, "policy": policy, **cell}
    files = [path, *fixture.get("dependencies", [])]
    return {
        **fixture,
        "snapshot_sha256": {name: hashlib.sha256((ROOT / name).read_bytes()).hexdigest()
                            for name in files},
        "tools": results,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, default=ROOT / "target/debug/tessera")
    parser.add_argument("--manifest", type=Path, default=FIXTURES / "matrix.json")
    parser.add_argument("--fixture", action="append", help="probe only this fixture (repeatable)")
    options = parser.parse_args()
    fixtures = json.loads(options.manifest.read_text(encoding="utf-8"))
    selected = options.fixture or list(fixtures)
    if unknown := set(selected) - fixtures.keys():
        parser.error(f"unknown fixtures: {', '.join(sorted(unknown))}")
    bin_path = options.bin.resolve()
    if not bin_path.is_file():
        parser.error(f"build Tessera first, or pass --bin: {bin_path}")
    tmp = (ROOT / "target/tmp").resolve()
    tmp.mkdir(parents=True, exist_ok=True)
    os.environ["TMPDIR"] = str(tmp)
    results = {}
    for name in selected:
        with tempfile.TemporaryDirectory(prefix="capabilities-", dir=tmp) as work:
            results[name] = probe(bin_path, fixtures[name], Path(work))
    with bin_path.open("rb") as binary:
        tool_sha256 = hashlib.file_digest(binary, "sha256").hexdigest()
    report = {
        "schema": 1,
        "tool_sha256": tool_sha256,
        "rustc": invoke(["rustc", "--version"]).stdout.decode().strip(),
        "fixtures": results,
        "gpu_execution": {"status": "unrun", "reason": "capability probe only lowers and builds"},
    }
    print(json.dumps(report, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()

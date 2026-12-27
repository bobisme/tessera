#!/usr/bin/env python3
"""Collect public CPU backend evidence without treating gaps as passing tests."""

import argparse
from collections import Counter
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

from native_first_failure_oracle import INDEX, ROOT

BACKENDS = ("rust", "cranelift", "llvm")
PACKAGED = BACKENDS[1:]
TEST_RESULT = re.compile(r"test result: ok\. 1 passed; 0 failed; 0 ignored")
SUCCESS = ("success", "deployment-test")
INT_LIMIT = ("this Int needs more than 64 bits, the limit of native builds; "
             "tessera run has no such limit")
# Effects of a row that may replace files. Each engine gets files of its own.
WRITES = (["io.stdout", "fs.replace_atomic"], ["fs.read", "fs.replace_atomic"])
STAGING = "native-array-staging allocations={} freed={} peak_bytes={} retained_bytes={}\n"


def is_refusal(value):
    """A pinned `[class, message fragment, operation, declaration line, call line]`.

    The last three are optional, in that order.
    """
    return (isinstance(value, list) and 2 <= len(value) <= 5
            and all(isinstance(part, str) and part for part in value[:3])
            and all(type(line) is int and line > 0 for line in value[3:]))


def load(name):
    data = json.loads((ROOT / "tests" / f"{name}.json").read_text())
    if data["version"] != 1:
        raise ValueError(f"unknown version in {name}")
    return data


def provider_grants(row):
    """Stdout always; the clock or a checked-in root with exact keys only for their effects."""
    if "control" in row:
        # A refused build never launches, so it grants and reports nothing.
        return "run_args" not in row and "host_effects" not in row
    args, effects = row.get("run_args", []), row.get("host_effects", ["io.stdout"])
    if any(name.startswith("net.") for name in effects):
        # `tessera run` cannot bind a transport; tests/native_network.rs does.
        return not args and row["expected"] == "missing_provider"
    if args[:1] != ["--stdout"]:
        return False
    if effects == ["io.stdout"]:
        return args == ["--stdout"] and "host_effects" not in row
    if effects == ["io.stdout", "time.wall"]:
        return args == ["--stdout", "--clock-wall"] or (
            args == ["--stdout"] and row["expected"] == "missing_provider")
    if effects == ["io.stdout", "time.monotonic", "time.timer"]:
        # Either clock binds the other, whose calls are then denied.
        return args == ["--stdout", "--clock-monotonic", "--timer"] or (
            args == ["--stdout", "--clock-monotonic"] and row["expected"] == "host_operation"
            or args == ["--stdout"] and row["expected"] == "missing_provider")
    if effects == ["io.stdout", "fs.read", "cli.args"]:
        # The program's own words come last, after `--`.
        if args.count("--args") != 1 or args[args.index("--args") + 1:][:1] != ["--"]:
            return False
        args = args[:args.index("--args")]
        if len(args) == 1:
            return False
    elif effects not in (["fs.read"], ["fs.readFile"], ["fs.read", "fs.readFile"],
                         ["io.stdout", "fs.read"], ["io.stdout", "fs.readFile"], *WRITES):
        return False
    if len(args) == 1:
        return row["expected"] == "missing_provider"
    root, *names = args[1:]
    path = root.removeprefix("--fs-root=")
    return (root != path and path.startswith("tests/fixtures/") and ".." not in path
            and (ROOT / path).is_dir()
            and all(re.fullmatch(r"--read=.+", name)
                    or effects in WRITES and re.fullmatch(r"--write=.+", name) for name in names))


def inventory():
    mapping = load("native_cpu_coverage")
    suites = load("native_cpu_suite_manifest")["rows"]
    cases = {}
    for row in load("native_acceptance_inventory")["rows"] + mapping["rows"]:
        name = row["id"]
        if (not re.fullmatch(r"[a-z0-9]+(?:-[a-z0-9]+)*", name)
                or name in cases or not (ROOT / row["source"]).is_file()
                or not re.fullmatch(r"bn-[a-z0-9]+", row["owner"])):
            raise ValueError(f"invalid or duplicate case {name}")
        if "control" in row and (set(row["control"]) != set(BACKENDS)
                                 or not all(map(is_refusal, row["control"].values()))):
            raise ValueError(f"incomplete backend refusal control in {name}")
        if "native_gap" in row and (not is_refusal(row["native_gap"]) or "control" in row
                                    or "stock_build_reject" in row):
            raise ValueError(f"expected one pinned native refusal in {name}")
        if "native_staging" in row and (
            row.get("expected") not in SUCCESS or "native_gap" in row
            or not isinstance(row["native_staging"], list) or len(row["native_staging"]) != 4
            or any(type(n) is not int or n < 0 for n in row["native_staging"])
        ):
            raise ValueError(f"expected [allocations, freed, peak bytes, retained bytes] in {name}")
        if "int_limit" in row and (
            not isinstance(row["int_limit"], dict) or not row["int_limit"].get("operation")
            or row["int_limit"].keys() - {"operation", "where", "stdout"}
            or row["expected"] == "resource_limit" or "control" in row or "native_gap" in row
        ):
            raise ValueError(f"expected the operation that needs more than 64 bits in {name}")
        if row.get("require_first_failure", True) is not True:
            raise ValueError(f"invalid first-failure requirement in {name}")
        if "target" in row and ("control" not in row or row["target"] != "cuda"):
            raise ValueError(f"only a refusal control may select another target in {name}")
        if "native_effects" in row and (row["native_effects"] is not True
                                        or not provider_grants(row)):
            raise ValueError(f"expected explicit stdout, clock and file grants for provider row {name}")
        if ("files" in row) != (row.get("host_effects") in WRITES
                                and row["expected"] != "missing_provider"):
            raise ValueError(f"expected the files that remain, exactly for a row that writes, in {name}")
        if "host_effects" in row and "native_effects" not in row:
            raise ValueError(f"host effects without a provider in {name}")
        if "native_tasks" in row and (row["native_tasks"] is not True
                                      or row.get("native_effects") or row.get("run_args")):
            raise ValueError(f"expected an effect-free task row in {name}")
        if "modules" in row and (
            not row.get("after_source_removal") or not isinstance(row["modules"], list)
            or not all(module.endswith(".tes") and (ROOT / module).is_file()
                       for module in row["modules"])
        ):
            raise ValueError(f"expected module files that are removed with the source in {name}")
        if "probe" not in row and "control" not in row and row.get("parity") != "excluded":
            if "input" not in row or "expected" not in row:
                raise ValueError(f"no executable expectation in {name}")
            if row["expected"] in SUCCESS and not isinstance(row.get("stdout"), str):
                raise ValueError(f"no expected stdout in {name}")
            if row["expected"] not in SUCCESS and not row.get("operation"):
                raise ValueError(f"no expected failure operation in {name}")
            if "logical_index" in row and (
                type(row["logical_index"]) is not int or row["logical_index"] < 0
            ):
                raise ValueError(f"invalid expected logical index in {name}")
        cases[name] = row
    for name, entry in mapping["suite_rows"].items():
        for case in entry.get("cases", []):
            if case not in cases or "probe" in cases[case] or cases[case].get("parity") == "excluded":
                raise ValueError(f"{case} is not a public case for suite mapping {name}")
            if "native_gap" in cases[case] and not entry.get("missing"):
                raise ValueError(f"suite mapping {name} hides the native gap {case}")
        if "intended" in entry:
            refused = {case for case in entry.get("cases", []) if "control" in cases[case]}
            if entry["intended"].keys() != refused or not all(entry["intended"].values()):
                raise ValueError(f"expected a reason for each refusal in suite mapping {name}")
        for release in entry.get("release_tests", []):
            source = ROOT / "tests" / f"{release['suite']}.rs"
            if (not isinstance(release.get("features"), list) or not source.is_file()
                    or not re.search(rf"\bfn\s+{re.escape(release['test'])}\s*\(",
                                     source.read_text())):
                raise ValueError(f"unknown release test in suite mapping {name}")
        if not any(entry.get(key) for key in ("cases", "missing", "excluded")):
            raise ValueError(f"empty suite mapping for {name}")
    if mapping["suite_rows"].keys() - {row["id"] for row in suites}:
        raise ValueError("unknown suite in coverage mapping")
    return cases, suites, mapping["suite_rows"]


def run(command, data="", timeout=120, env=None):
    try:
        proc = subprocess.run(command, cwd=ROOT, input=data, encoding="utf-8",
                              capture_output=True, timeout=timeout, env=env)
        result = {"status": proc.returncode, "stdout": proc.stdout, "stderr": proc.stderr}
    except (OSError, subprocess.TimeoutExpired, UnicodeError) as error:
        result = {"error": str(error)}
    return {"command": [str(arg) for arg in command], **result}


def diagnostic(result):
    try:
        value = json.loads(result.get("stderr", ""))
    except json.JSONDecodeError:
        return {}
    if (isinstance(value, dict) and isinstance(value.get("class"), str)
            and isinstance(value.get("message"), str)):
        return value
    return {}


def differences(reference, actual, *, effects=False):
    """Retain structured differences even when status or diagnostic format changes."""
    kinds = []
    if reference["status"] != actual["status"]:
        kinds.append("exit-status")
    if reference["stdout"] != actual["stdout"]:
        kinds.append("effect-output" if effects else "stdout")
    if reference["status"] != 0 and actual["status"] != 0:
        left, right = diagnostic(reference), diagnostic(actual)
        if not left or not right:
            if reference["stderr"] != actual["stderr"] or left != right:
                kinds.append("diagnostic-protocol")
            return kinds
        fields = {
            "failure-class": {"class"},
            "failure-operation": {"operation"},
            "source-provenance": {"declaration", "call", "related"},
            "diagnostic-message": {"message"},
        }
        for kind, keys in fields.items():
            if {k: v for k, v in left.items() if k in keys} != {
                k: v for k, v in right.items() if k in keys
            }:
                kinds.append(kind)
        if INDEX.findall(left.get("message", "")) != INDEX.findall(right.get("message", "")):
            kinds.append("logical-index")
        covered = set().union(*fields.values())
        if left.keys() - covered != right.keys() - covered or any(
            left[key] != right.get(key) for key in left.keys() - covered
        ):
            kinds.append("diagnostic-metadata")
    elif reference["stderr"] != actual["stderr"]:
        kinds.append("stderr")
    if reference.get("files") != actual.get("files"):
        kinds.append("files")
    return kinds


def expectation_differences(row, result):
    """Check fixture facts independently of agreement between implementations."""
    if "error" in result:
        return ["run-unavailable"]
    kinds = []
    success = row["expected"] in SUCCESS
    if result["status"] != (0 if success else 1):
        kinds.append("exit-status")
    if result["stdout"] != row.get("stdout", ""):
        kinds.append("effect-output" if "--stdout" in row.get("run_args", []) else "stdout")
    if "files" in row and result["files"] != row["files"]:
        kinds.append("files")
    if not success:
        failure = diagnostic(result)
        if failure.get("class") != row["expected"]:
            kinds.append("failure-class")
        if failure.get("operation") != row["operation"]:
            kinds.append("failure-operation")
        if "message" in row and failure.get("message") != row["message"]:
            kinds.append("diagnostic-message")
        if not failure.get("message", "").endswith(row.get("message_end", "")):
            kinds.append("diagnostic-message")
        if "logical_index" in row:
            indices = INDEX.findall(failure.get("message", ""))
            if indices != [str(row["logical_index"])]:
                kinds.append("logical-index")
    return kinds


def expected_of_builds(row):
    """`tessera run` gives a row with `int_limit` its exact result. A build stops
    with this error at the operation that needs more than 64 bits. Its message
    ends with `where`, and `stdout` is what the row wrote before."""
    if "int_limit" not in row:
        return row
    limit = row["int_limit"]
    return {**{key: value for key, value in row.items() if key not in ("logical_index", "message")},
            "expected": "resource_limit", "operation": limit["operation"],
            "message_end": INT_LIMIT + limit.get("where", ""), "stdout": limit.get("stdout", "")}


def run_row(row, stage, engine, command, options):
    """Run one engine. If the row may write, give it a new copy of the files and
    record what is left in it."""
    if "files" not in row:
        return run([*command, *options], row["input"])
    at = next(at for at, option in enumerate(options) if option.startswith("--fs-root="))
    root = stage / "files" / f"{row['id']}-{engine}"
    shutil.copytree(ROOT / options[at].removeprefix("--fs-root="), root)
    result = run([*command, *options[:at], f"--fs-root={root}", *options[at + 1:]], row["input"])
    # Latin-1 shows every byte, also of a file that is not text.
    left = {str(path.relative_to(root)): path.read_bytes().decode("latin-1")
            for path in sorted(root.rglob("*")) if path.is_file()}
    return {**result, "files": left}


def executable_identity(path):
    try:
        digest = hashlib.sha256()
        with path.open("rb") as contents:
            for chunk in iter(lambda: contents.read(1024 * 1024), b""):
                digest.update(chunk)
        return {"path": str(path), "sha256": digest.hexdigest()}
    except OSError as error:
        return {"path": str(path), "error": str(error)}


def source_identity():
    head = run(["git", "rev-parse", "--verify", "HEAD"])
    status = run(["git", "status", "--porcelain=v1", "--untracked-files=normal"])
    return (
        head["stdout"].strip() if head.get("status") == 0 else None,
        status["stdout"] if status.get("status") == 0 else None,
    )


def stage_runtime(distribution, stage):
    runtime = stage / "runtime"
    runtime.mkdir()
    requirement = stage / "requirement.json"
    result = run([distribution, runtime, "runtime/native_cpu/package_core_v1.c"], timeout=600)
    if result.get("status") == 0:
        requirement.write_text(result["stdout"])
        return ["--runtime-dir", runtime, "--runtime-requirement", requirement], result
    return None, result


# What `storage` in an inventory calls the effects on files.
FILE_ACCESS = (("read", {"fs.read", "fs.readFile"}), ("write", {"fs.write"}), ("rename", {"fs.rename"}), ("atomic_replace", {"fs.replace_atomic"}))


def build_backend(tessera, row, source, backend, destination, package):
    if backend in PACKAGED and package is None:
        return {"kind": "unavailable", "reason": "runtime staging failed"}
    entry = ["--only", row["only"]] if "only" in row else []
    provider = backend in PACKAGED and row.get("native_effects", False)
    tasks = backend in PACKAGED and row.get("native_tasks", False)
    result = run([tessera, "build", source, "--backend", backend,
                  *entry, *(package if backend in PACKAGED else []),
                  *(["--native-effects"] if provider else []),
                  *(["--native-tasks"] if tasks else []),
                  *(["--target", row["target"]] if "target" in row else []),
                  *(["--require-first-failure"] if "require_first_failure" in row else []),
                  # Refused for every other target, which would hide the reason.
                  *([] if "target" in row else ["--dependency-inventory"]),
                  "--json", "-o", destination], timeout=600)
    published = os.path.lexists(destination)
    cell = {"build": result, "published": published}
    if "error" in result:
        return {"kind": "unavailable", **cell}
    failure = diagnostic(result)
    kind = failure.get("class")
    message = failure.get("message", "")
    if result["status"] != 0:
        if published or result["stdout"]:
            return {"kind": "invalid-refusal", **cell}
        if f"{backend} backend unavailable:" in message:
            return {"kind": "unavailable", **cell}

    def refused(expected, fragment, *location):
        actual = (failure.get("operation"), *(
            (failure.get(site) or {}).get("line") for site in ("declaration", "call")))
        return (result["status"] == 1 and kind == expected and fragment in message
                and tuple(location) == actual[:len(location)])

    if "control" in row:
        matched = refused(*row["control"][backend])
        return {"kind": "refused-control" if matched else "control-mismatch", **cell}
    if "native_gap" in row and backend in PACKAGED:
        # The pin goes stale, and blocks as a mismatch, once native builds it.
        matched = refused(*row["native_gap"])
        return {"kind": "refused-gap" if matched else "gap-mismatch", **cell}
    if result["status"] != 0:
        if result["status"] == 1 and row.get("stock_build_reject") in (
            message, result["stderr"].strip()
        ):
            return {"kind": "documented-build-rejection", **cell}
        kind = "unsupported" if result["status"] == 1 and kind == "unsupported_target" else "build-failure"
        return {"kind": kind, **cell}
    try:
        artifact_inventory = json.loads(result["stdout"])
    except json.JSONDecodeError:
        artifact_inventory = {}
    identified = (isinstance(artifact_inventory, dict)
                  and artifact_inventory.get("target") == "cpu"
                  and artifact_inventory.get("artifact") == str(destination))
    if identified and backend in PACKAGED:
        sockets = any(name.startswith("net.") for name in row.get("host_effects", []))
        launcher = ("native-network-v1" if sockets else
                    "native-provider-v1" if provider or tasks else "native-launcher-v1")
        identified = (artifact_inventory.get("backend") == backend
                      and artifact_inventory.get("launcher") == launcher
                      and artifact_inventory.get("runtime_components") == ["cpu-core-v1"])
        if provider:
            effects = row.get("host_effects", ["io.stdout"])
            access = [name for name, needs in FILE_ACCESS if needs & set(effects)]
            storage = [entry.get("access") for entry in artifact_inventory.get("storage", [])]
            identified = (identified and artifact_inventory.get("host_effects") == effects
                          and artifact_inventory.get("external_services") == []
                          and storage == ([access] if access else [])
                          and ("network" in artifact_inventory) == sockets)
    elif identified:
        identified = (artifact_inventory.get("backend", "rust") == "rust"
                      and "launcher" not in artifact_inventory)
    if not destination.is_file() or not identified:
        return {"kind": "invalid-artifact", **cell}
    return {"kind": "built", **cell}


def staging_evidence(row, command, reference):
    """Rerun with the launcher's own counters; views must not be copied."""
    result = run(command, row["input"], env={**os.environ, "TESSERA_NATIVE_ARRAY_STATS": "1"})
    matched = (result.get("status") == 0 and result["stdout"] == reference["stdout"]
               and result["stderr"] == STAGING.format(*row["native_staging"]))
    return {"kind": "match" if matched else "staging-mismatch", "run": result}


def case_evidence(row, tessera, stage, package, suite_env):
    name = row["id"]
    if row.get("parity") == "excluded":
        return {"kind": "excluded", "cells": {}}
    if "probe" in row:
        suite, test = row["probe"]
        result = run(["cargo", "test", "--locked", "--no-default-features", "-j4",
                      "--test", suite, test, "--", "--exact"], timeout=1800, env=suite_env)
        passed = result.get("status") == 0 and TEST_RESULT.search(result["stdout"])
        return {"kind": "private-probe", "passed": bool(passed), "probe": result,
                "cells": {backend: {"kind": "not-applicable"} for backend in BACKENDS}}

    cells = {}
    source = row["source"]
    if row.get("after_source_removal"):
        source = stage / f"{name}.tes"
        source.write_bytes((ROOT / row["source"]).read_bytes())
        # Modules keep their names, since the source imports them by name.
        modules = [stage / Path(module).name for module in row.get("modules", [])]
        for module, copy in zip(row.get("modules", []), modules):
            copy.write_bytes((ROOT / module).read_bytes())
    options = [*(["--dims", row["dims"]] if "dims" in row else []),
               "--json", *row.get("run_args", [])]
    oracle = None
    if "control" not in row:
        entry = ["--only", row["only"]] if "only" in row else []
        oracle = run_row(row, stage, "run", [tessera, "run", source, "-", *entry], options)
        expected_delta = expectation_differences(row, oracle)
        cells["interpreter"] = {
            "kind": "oracle-mismatch" if expected_delta else "oracle",
            "run": oracle,
            "differences_from_expectation": expected_delta,
        }
    destinations = {backend: stage / f"{name}-{backend}" for backend in BACKENDS}
    for backend, destination in destinations.items():
        cells[backend] = build_backend(tessera, row, source, backend, destination, package)
    if row.get("after_source_removal"):
        source.unlink()
        for module in modules:
            module.unlink()
    for backend, destination in destinations.items():
        cell = cells[backend]
        if cell["kind"] != "built":
            continue
        result = run_row(row, stage, backend, [destination], options)
        cell["run"] = result
        expected_delta = expectation_differences(expected_of_builds(row), result)
        cell["differences_from_expectation"] = expected_delta
        if "error" in result:
            cell["kind"] = "run-unavailable"
        elif cells["interpreter"]["kind"] != "oracle":
            cell["kind"] = "oracle-mismatch"
        else:
            delta = ([] if "int_limit" in row
                     else differences(oracle, result, effects="--stdout" in options))
            cell.update(kind="mismatch" if delta or expected_delta else "match", differences=delta)
            if "native_staging" in row and backend in PACKAGED:
                cell["staging"] = staging_evidence(row, [destination, *options], result)
                if cell["staging"]["kind"] != "match":
                    cell["kind"] = "mismatch"
    rust = cells["rust"]
    if "run" in rust and "status" in rust["run"]:
        for backend in PACKAGED:
            cell = cells[backend]
            if "run" in cell and "status" in cell["run"]:
                cell["differences_from_rust"] = differences(
                    rust["run"], cell["run"], effects="--stdout" in options)
                if cell["differences_from_rust"] and cell["kind"] == "match":
                    cell["kind"] = "mismatch"
                    cell["comparison"] = "agrees-with-interpreter-not-rust"

    expected_kind = "refused-control" if "control" in row else "match"
    kinds = {cells[backend]["kind"] for backend in BACKENDS}
    if kinds == {expected_kind}:
        kind = "refuse-control" if "control" in row else "match"
    elif "native_gap" in row:
        # Always a blocker: the reference paths work and native refuses.
        pinned = (cells["interpreter"]["kind"] == "oracle" and rust["kind"] == "match"
                  and all(cells[backend]["kind"] == "refused-gap" for backend in PACKAGED))
        kind = "native-gap" if pinned else "blocked"
    elif cells.get("interpreter", {}).get("kind") == "oracle" and kinds <= {
            "documented-build-rejection", "unsupported"}:
        kind = "interpreter-only"
    else:
        kind = "blocked"
    return {"kind": kind, "cells": cells}


def release_evidence(release, suite_env):
    """Run one packaged release test by name, including tests ignored by default."""
    features = ["--features", ",".join(release["features"])] if release["features"] else []
    result = run(["cargo", "test", "--locked", "--no-default-features", *features, "-j4",
                  "--test", release["suite"], release["test"],
                  "--", "--exact", "--include-ignored"], timeout=1800, env=suite_env)
    passed = result.get("status") == 0 and TEST_RESULT.search(result["stdout"])
    return {"kind": "release-test-pass" if passed else "release-test-failure",
            **release, "run": result}


def suite_evidence(row, mapping, cases, suite_env):
    """A stock Rust suite pass cannot stand in for a packaged cell."""
    if row["parity"] == "excluded":
        return {"kind": "excluded"}
    result = run([sys.executable, "tests/native_cpu_suite_manifest.py", "--run", row["id"]],
                 timeout=1900, env=suite_env)
    rust = {"kind": "rust-suite-pass" if result.get("status") == 0 else "rust-suite-failure",
            "run": result}
    releases = [release_evidence(release, suite_env)
                for release in mapping.get("release_tests", [])]
    mapped = mapping.get("cases", [])
    packaged = {}
    for backend in PACKAGED:
        observed = {name: cases[name]["cells"].get(backend, {}).get("kind", "missing")
                    for name in mapped}
        if any(kind not in ("match", "refused-control") for kind in observed.values()):
            kind = "blocked"
        elif mapping.get("missing") or not observed:
            kind = "missing"
        else:
            kind = "mapped"
        packaged[backend] = {"kind": kind, "cases": observed}
    passed = rust["kind"] == "rust-suite-pass" and all(
        cell["kind"] == "mapped" for cell in packaged.values()) and all(
        release["kind"] == "release-test-pass" for release in releases)
    # Whether the gap that the inventory names is all that is wrong here.
    only_missing = (bool(mapping.get("missing")) and rust["kind"] == "rust-suite-pass" and all(
        cell["kind"] == "missing" for cell in packaged.values()) and all(
        release["kind"] == "release-test-pass" for release in releases))
    return {"kind": "mapped" if passed else "blocked", "only_missing": only_missing,
            "rust": rust, **packaged,
            **({"release_tests": releases} if releases else {}),
            **({"intended": mapping["intended"]} if "intended" in mapping else {}),
            "missing": mapping.get("missing") or ("No mapping recorded." if not mapped else None)}


def check_accepted(accepted, mapping):
    """Bob's decisions on gaps that may remain when native becomes the default."""
    for name, entry in accepted.items():
        if (set(entry) != {"missing", "decision", "owner"}
                or not all(isinstance(value, str) and value for value in entry.values())
                or not re.fullmatch(r"bn-[a-z0-9]+", entry["owner"])
                or not re.match(r"Bob, \d{4}-\d{2}-\d{2}: ", entry["decision"])):
            raise ValueError(f"expected missing, decision and owner in the accepted gap {name}")
        # A gap that grows or closes needs another decision.
        if entry["missing"] != mapping.get(name, {}).get("missing"):
            raise ValueError(f"the accepted gap {name} is not the one of its suite")


def split_blockers(blockers, suite_rows, accepted):
    """The blockers of the switch, and those that a decision accepts for it.

    Only a whole suite can be accepted, and only while the gap that the
    decision names is its only fault. A case is never accepted.
    """
    may_stay = [f"suite:{name}" for name in accepted
                if suite_rows.get(name, {}).get("kind") == "blocked"
                and suite_rows[name]["only_missing"]]
    return ([name for name in blockers if name not in may_stay],
            [name for name in blockers if name in may_stay])


def normalized(value, stage):
    """Keep row evidence and commands readable outside this checkout."""
    if isinstance(value, str):
        return value.replace(str(stage), "<stage>").replace(str(ROOT), "<repo>")
    if isinstance(value, list):
        return [normalized(item, stage) for item in value]
    if isinstance(value, dict):
        return {key: normalized(item, stage) for key, item in value.items()}
    return value


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, help="use an existing CLI executable")
    parser.add_argument("--distribution", type=Path, help="use an existing runtime stager executable")
    parser.add_argument("--row", action="append", help="run only a named case (exit 0 may be partial)")
    parser.add_argument("--part", help="run only the cases of a named part, such as ci")
    parser.add_argument("--for", dest="purpose", choices=("parity", "switch"), default="parity",
                        help="switch: exit 0 if only gaps remain that were accepted for the switch "
                             "of the default backend; the report lists them")
    parser.add_argument("--validate", action="store_true", help="check mapping without compiling")
    args = parser.parse_args()
    cases, suites, mapping = inventory()
    inventoried = load("native_cpu_coverage")
    parts, accepted = inventoried["parts"], inventoried["accepted_for_switch"]
    check_accepted(accepted, mapping)
    for name, rows in parts.items():
        if len(set(rows)) != len(rows) or set(rows) - cases.keys():
            raise ValueError(f"unknown or repeated rows in the part {name}: "
                             f"{sorted(set(rows) - cases.keys())}")
    if args.part is not None:
        if args.part not in parts:
            parser.error(f"unknown part: {args.part}")
        args.row = [*(args.row or []), *parts[args.part]]
    if args.purpose == "switch" and args.row:
        parser.error("--for switch needs the full inventory")
    if args.validate:
        print(f"{len(cases)} cases and {len(suites)} suite rows validated")
        return 0
    unknown = set(args.row or []) - cases.keys()
    if unknown:
        parser.error(f"unknown rows: {', '.join(sorted(unknown))}")
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve() / "debug"
    tessera = (args.cli or target / "tessera").resolve()
    distribution = (args.distribution or target / "examples/native-runtime-distribution").resolve()

    os.environ["CUDA_VISIBLE_DEVICES"] = ""
    os.environ["LC_ALL"] = "C"
    os.environ["CARGO_BUILD_JOBS"] = "4"
    os.environ["CARGO_TERM_COLOR"] = "never"
    for knob in ("TESSERA_NATIVE_ARRAY_STATS", "TESSERA_TEST_ARRAY_ALLOCATIONS"):
        os.environ.pop(knob, None)
    # Cargo's top-level tessera executable is shared across feature sets.
    # Keep stock test builds from replacing the supplied packaged compiler.
    suite_env = {**os.environ, "CARGO_TARGET_DIR": str(target.parent / "native-coverage-suites")}
    executables = {"cli": executable_identity(tessera), "distribution": executable_identity(distribution)}
    revision, source_status = source_identity()
    # Under the target directory: /tmp is often in memory, where no file can be
    # replaced durably.
    with tempfile.TemporaryDirectory(dir=target) as temp:
        stage = Path(temp)
        package, staged = stage_runtime(distribution, stage)
        observed = {name: case_evidence(cases[name], tessera, stage, package, suite_env)
                    for name in cases if not args.row or name in args.row}
        suite_rows = {}
        if not args.row:
            suite_rows = {row["id"]: {**row, **suite_evidence(
                row, mapping.get(row["id"], {}), observed, suite_env)} for row in suites}
        blockers = [
            name for name, cell in observed.items()
            if cell["kind"] not in ("match", "excluded", "refuse-control", "private-probe")
            or cell["kind"] == "private-probe" and not cell["passed"]
        ] + [f"suite:{name}" for name, cell in suite_rows.items() if cell["kind"] == "blocked"]
        for name, path in (("cli", tessera), ("distribution", distribution)):
            if "sha256" not in executables[name]:
                blockers.append(f"provenance:{name}-unreadable")
            elif executable_identity(path) != executables[name]:
                blockers.append(f"provenance:{name}-changed")
        if revision is None or source_status is None:
            blockers.append("provenance:source-unavailable")
        elif source_identity() != (revision, source_status):
            blockers.append("provenance:source-state-changed")
        remaining, accepted_blockers = blockers, []
        if args.purpose == "switch":
            remaining, accepted_blockers = split_blockers(blockers, suite_rows, accepted)
        report = {
            "version": 1,
            "scope": "selected-cases" if args.row else "full-inventory",
            "revision": revision,
            "dirty": bool(source_status) if source_status is not None else None,
            "executables": executables,
            "toolchains": {tool: run([tool, "--version"]) for tool in ("rustc", "cc")},
            "policy": "Required mismatches and missing evidence block parity. This report does not authorize rollout.",
            "purpose": args.purpose,
            "gate": ("blocked" if remaining else "partial" if args.row
                     else "pass-with-accepted-gaps" if accepted_blockers else "pass"),
            "blockers": remaining,
            "accepted_blockers": {name: accepted[name.removeprefix("suite:")]
                                  for name in accepted_blockers},
            "runtime_staging": staged,
            "case_counts": Counter(cell["kind"] for cell in observed.values()),
            "cases": {name: {**cases[name], **cell} for name, cell in observed.items()},
            "suites": suite_rows,
        }
        print(json.dumps(normalized(report, stage), indent=2, ensure_ascii=True))
    for name in accepted_blockers:
        entry = accepted[name.removeprefix("suite:")]
        print(f"accepted for the switch: {name} ({entry['owner']}): {entry['missing']}",
              file=sys.stderr)
    return bool(remaining)


if __name__ == "__main__":
    sys.exit(main())

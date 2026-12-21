#!/usr/bin/env python3
"""Run application regressions and capability probes against the same local build."""

import argparse
import json
import os
import platform
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

import capability_matrix as matrix


ROOT = matrix.ROOT
BASE = json.loads((matrix.FIXTURES / "matrix.json").read_text())
FIXTURES = {
    "statistics": {**BASE["import_cross_package"], "input": "1 2 3 4 5",
                   "dependencies": [*BASE["import_cross_package"]["dependencies"],
                                    "examples/packages/analysis/src/selection.tes"]},
    "word_count": {"source": "examples/std-word-count-cli.tes",
                   "dependencies": ["examples/textFormats.tes"]},
    "streaming": {"source": "examples/std-word-count-stream.tes",
                  "dependencies": ["examples/textFormats.tes"]},
    "json": {"source": "examples/std-json.tes", "input": r'["{\"β\":1.20}"]'},
    "store": {"source": "examples/persistent-store.tes", "input": '["get","db","x",""]'},
    "http": {
        "source": "examples/packages/http-service/src/main.tes",
        "dependencies": ["examples/packages/http-service/tessera.toml",
                         "examples/packages/http-service/src/service.tes",
                          "examples/packages/http-service/src/workload.tes",
                          "stdlib/1/machine.tes",
                         "examples/packages/http-service/src/worker.tes"],
        "input": "[[123,125]]",
    },
    "register": {
        "source": "examples/replicated-register.tes",
        "input": json.dumps([{"version": 1, "value": "first"},
                             {"version": 2, "value": "second"},
                             [{"replica": index, "incoming": {"version": 2, "value": "second"}}
                              for index in range(3)], True]),
    },
    "training": {
        "source": "examples/shakespeare.tes",
        "dependencies": ["examples/batched-symbolic.tes",
                         *sorted(str(p.relative_to(ROOT)) for p in
                                 (ROOT / "examples/shakespeare_train").glob("*.rs"))],
        "input": '["tiny.txt","A",{"generator":"philox4x32-10/1","seed":42,"path":[]},0]',
    },
    **{name: BASE[name] for name in
       ("import_missing_export", "contract_precondition", "record_bad_field")},
}

for name, line, capability in [
    ("word_count", 32, "cli.args"), ("streaming", 26, "cli.args"),
    ("store", 26, "fs.read"), ("training", 80, "fs.read"),
]:
    FIXTURES[name]["reject"] = {"interpreter": {
        "line": line, "reason": "^no provider bound for " + re.escape(capability) + "$",
    }}

SUITES = {
    "statistics": "stats modules git_packages spec ci_evidence check contracts gaps",
    "word_count": "file_cli streams bounded_read text_formats",
    "json": "std_json json_conformance",
    "store": "persistent_store atomic_replacement files_v2 replay replay_minimize replay_regression native_simulation billing_recovery",
    "http": "http_service tasks network simulation_tasks machine",
    "register": "replicated_register simulation_scheduler simulation_network simulation_network_scheduler simulation_replay",
    "training": "shakespeare batched_symbolic gradients parameter_groups",
    "execution": "application backend_differential results failure_order array_helpers array_rank flow polymorphism",
    "lifetime": "memory reuse array_view resources",
    "interfaces": "abi edition edition_migration service",
}


def execute(command, *, tests=False, proof=False):
    # The selection gate requires a fresh check even on a warm developer host.
    env = {**os.environ, "TESSERA_CACHE_DIR": "off"} if proof else None
    try:
        result = subprocess.run(command, cwd=ROOT, capture_output=True, text=True,
                                errors="replace", timeout=1800, env=env)
    except (OSError, subprocess.TimeoutExpired) as error:
        return {"status": "internal error", "diagnostic": str(error)}
    row = {"command": command, "status": "passed" if result.returncode == 0 else "failed"}
    if proof:
        row["evidence"] = [line for line in result.stdout.splitlines()
                           if "checked StableTop.selection_contract" in line]
        if not row["evidence"]:
            row["status"] = "failed"
    if tests:
        counts = re.findall(r"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored",
                            result.stdout)
        for i, key in enumerate(("passed", "failed", "ignored")):
            row[key] = sum(int(c[i]) for c in counts)
        # Generated backend tests may print their own nested harness summaries.
        if len(counts) < max(1, command.count("--test")) or any(int(c[0]) == 0 for c in counts):
            row["status"] = "failed"
    if "--ignored" in command and result.returncode == 0 and "hardware unavailable:" in result.stderr:
        row["status"] = "hardware unavailable"
    if row["status"] != "passed":
        row["diagnostic"] = matrix.localized(result.stdout[-4000:] + result.stderr[-4000:])
    return row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gpu", action="store_true", help="also execute the NVIDIA differential")
    options = parser.parse_args()
    tmp = ROOT / "target/tmp"
    tmp.mkdir(parents=True, exist_ok=True)
    os.environ["TMPDIR"] = str(tmp)
    os.environ.setdefault("CARGO_BUILD_JOBS", "2")
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    binary = target / "debug/tessera"
    cargo = ["cargo", "test", "--locked", "--offline", "--no-fail-fast", "--quiet"]
    checks = {"build": execute(["cargo", "build", "--locked", "--offline", "--bin", "tessera"])}
    if checks["build"]["status"] != "passed":
        print(json.dumps(checks, indent=2))
        return 1
    for name, suites in SUITES.items():
        checks[name] = execute(cargo + [arg for suite in suites.split() for arg in ("--test", suite)],
                               tests=True)
    checks["resume"] = execute(cargo + ["--example", "shakespeare_train", "--", "--include-ignored"],
                               tests=True)
    checks["selection_proof"] = execute(
        [str(binary), "check", "examples/packages/analysis/src/selection.tes"], proof=True)
    checks["stale_proof"] = execute(
        cargo + ["--test", "ci_evidence", "--", "--ignored"],
        tests=True)
    os.environ["PATH"] = str(binary.parent) + os.pathsep + os.environ["PATH"]
    for script in ("std", "view"):
        checks[f"editor_{script}"] = execute(
            ["nvim", "--headless", "-u", "NONE", "-l", f"editors/nvim/tests/{script}.lua"])
    gpu = {"status": "unrun"}
    if options.gpu:
        if shutil.which("nvidia-smi") and execute(["nvidia-smi", "-L"])["status"] == "passed":
            gpu = execute(cargo + ["--test", "backend_differential",
                                   "gpu_agrees_under_documented_policy", "--", "--ignored",
                                   "--nocapture"], tests=True)
            if gpu["status"] != "hardware unavailable":
                checks["gpu"] = gpu
        else:
            gpu = {"status": "hardware unavailable", "reason": "nvidia-smi -L unavailable or failed"}
    with tempfile.TemporaryDirectory(dir=tmp) as folder:
        manifest = Path(folder) / "workloads.json"
        manifest.write_text(json.dumps(FIXTURES))
        report = json.loads(subprocess.check_output(
            [sys.executable, str(ROOT / "tests/capability_matrix.py"), "--bin", str(binary),
             "--manifest", str(manifest)], cwd=ROOT))
    report.update(checks=checks, gpu_execution=gpu)
    failures = [name for name, check in checks.items() if check["status"] != "passed"]
    required_cpu = {"statistics"}
    if (sys.platform == "linux" and platform.machine() == "x86_64"
            and platform.libc_ver()[0] == "glibc"):
        required_cpu.update(("word_count", "streaming", "store"))
    for name, fixture in report["fixtures"].items():
        for tool, cell in fixture["tools"].items():
            if "expected_rejection" in cell:
                passed = cell["matches_expectation"]
            elif tool in ("cpu_build", "gpu_lowering") and not (
                    tool == "cpu_build" and name in required_cpu):
                passed = cell["status"] in ("accepted", "unsupported")
            else:
                passed = cell["status"] == "accepted"
            if not passed:
                failures.append(f"{name}/{tool}")
    report["failed_gates"] = failures
    print(json.dumps(report, indent=2, ensure_ascii=False))
    return int(bool(failures))


if __name__ == "__main__":
    sys.exit(main())

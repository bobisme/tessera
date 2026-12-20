"""Black-box Lean compatibility trial. No verdict enters the Tessera cache."""

import argparse
import asyncio
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import re
import shutil
import statistics
import subprocess
import tempfile
import time


HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
ALLOWED = {"propext", "Quot.sound", "Classical.choice"}


def export(tessera, directory, name):
    if name == "day1":
        path = ROOT / "examples/day1.tes"
    else:
        path = directory / f"{name}.tes"
        path.write_bytes(subprocess.check_output([
            tessera, "synth", ROOT / f"examples/specs/{name}.tes", "--source", "--no-lean"
        ]))
    return subprocess.check_output([tessera, "plan", path, "--lean"], text=True)


def named(source):
    """Ask the checker for the dependencies of the actual generated declarations."""
    lines = []
    names = []
    for line in source.splitlines():
        if line.startswith("example "):
            name = f"trialProof{len(names)}"
            line = line.replace("example ", f"theorem {name} ", 1)
            names.append(name)
        lines.append(line)
    if not names:
        raise ValueError("Plan had no proof declarations")
    return "\n".join(lines + [f"#print axioms {name}" for name in names]) + "\n"


def corpus(tessera, directory):
    yield "identity", True, "theorem trialProof0 (n : Nat) : n = n := rfl\n#print axioms trialProof0\n"
    yield "falseIdentity", False, "theorem trialProof0 (n : Nat) : n = n + 1 := rfl\n#print axioms trialProof0\n"
    yield "admitted", False, "theorem trialProof0 : False := by sorry\n#print axioms trialProof0\n"
    for name, mutations in [
        ("day1", [
            ("direction", "bounded (rank true)", "bounded (rank false)"),
            ("cutoff", "true) 3 rows", "true) 2 rows"),
        ]),
        ("positive-three", [
            ("filter", "Flow.filter", "Flow.reverse"),
            ("presentation", "Flow.reversePick", "Flow.sortPick"),
            ("membership", "Selects false", "Selects true"),
            ("available", "xs.countP positive", "xs.length"),
            ("order", "Ordered true", "Ordered false"),
        ]),
        ("top-three-seven", [
            ("fit", "fit : k ≤ cap", "fit : cap ≤ k"),
            ("capacity", "h : cap ≤", "h : k ≤"),
            ("table", "let rows := frequencyRows xs", "let rows := frequencyRows xs.reverse"),
            ("rank", "FrequencyResult q.1", "FrequencyResult (!q.1)"),
        ]),
    ]:
        plan = named(export(tessera, directory, name))
        yield name, True, plan
        for label, before, after in mutations:
            if plan.count(before) != 1:
                raise ValueError((label, before))
            yield f"{name}.{label}", False, plan.replace(before, after)
    for k in range(4, 9):
        header = (ROOT / "examples/specs/smallest-three.tes").read_text().replace("3", str(k))
        path = directory / "edit.tes"
        path.write_text(subprocess.check_output(
            [tessera, "synth", "-", "--no-lean", "--source"], input=header, text=True
        ))
        yield f"edit{k}", True, named(subprocess.check_output(
            [tessera, "plan", path, "--lean"], text=True
        ))


def invoke(cmd, cwd, *, extra_env=None, timeout=60, **kwargs):
    start = time.monotonic()
    try:
        proc = subprocess.run(cmd, cwd=cwd, env={**os.environ, "LEAN_PATH": str(cwd),
                                                **(extra_env or {})},
                              text=True, capture_output=True, timeout=timeout, **kwargs)
    except subprocess.TimeoutExpired:
        return None, "timeout", timeout*1000
    return proc.returncode, proc.stdout + proc.stderr, round((time.monotonic() - start) * 1000, 2)


def dependencies(text):
    entries = {}
    for name, deps in re.findall(
        r"'(trialProof\d+)' (?:does not depend on any axioms|depends on axioms:\s*\[([^]]*)\])", text
    ):
        entries[name] = sorted(s.strip() for s in deps.split(",") if s.strip())
    return entries


def compile_plans(lean, out, reference):
    """Build a closed set of uniquely named modules for a second kernel."""
    plans = out / "plans"
    plans.mkdir()
    shutil.copyfile(out / "StableTop.olean", plans / "StableTop.olean")
    for i, case in enumerate(reference):
        if not case["valid"]:
            continue
        module = f"Trial{i}"
        source = (out / (case["name"] + ".lean")).read_text()
        source = source.replace("trialProof", f"{module}.trialProof")
        (plans / (module + ".lean")).write_text(source)
        code, text, _ = invoke([lean, "-DwarningAsError=true", "-o", module + ".olean",
                                module + ".lean"], plans)
        if code != 0 or dependencies(text.replace(module + ".", "")) != case["dependencies"]:
            raise RuntimeError((module, text[:500]))


def closure(plans, lib, dest):
    """Stage only Init, Std and trial objects; include Lean 4 split-module files."""
    dest.mkdir()
    for family in ("Init", "Std"):
        for path in [lib / (family + ".olean"), *(lib / family).rglob("*.olean")]:
            target = dest / path.relative_to(lib)
            target.parent.mkdir(parents=True, exist_ok=True)
            for suffix in ("", ".server", ".private"):
                src = path.with_name(path.name + suffix)
                if src.is_file():
                    shutil.copyfile(src, target.with_name(target.name + suffix))
    for obj in plans.glob("*.olean"):
        shutil.copyfile(obj, dest / obj.name)


def report_kernel(out, text, ms):
    status = json.loads(text)
    fields = ["outcome", "authority", "policy", "scope", "modulesChecked",
              "declarationsChecked", "k2Checked", "g1Satisfied", "extensionsInterpreted"]
    result = {k: status[k] for k in fields}
    if (status["outcome"] != "complete" or status["authority"] is not True
            or status["policy"] != "release" or status["scope"] != "closed-module-set-declarations"):
        raise RuntimeError("Unexpected checker scope or verdict")
    result["ms"] = ms
    modules = {}
    with (out / "receipts.jsonl").open() as receipts:
        for line in receipts:
            row = json.loads(line)
            name = row.get("module", "")
            if name == "StableTop" or name.startswith("Trial"):
                if name in modules:
                    raise RuntimeError(f"Duplicate module receipt: {name}")
                modules[name] = {k: row[k] for k in ("agreementGrounds", "declarationsChecked")}
                modules[name]["skipped"] = row["checkerPolicy"]["skipped"]
    expected = {path.stem for path in (out / "plans").glob("*.olean")}
    if set(modules) != expected:
        raise RuntimeError("Missing or unexpected module receipts")
    result["modules"] = modules
    result["allTrialBodiesChecked"] = True
    reference = json.loads((out / "reference.json").read_text())
    for index, item in enumerate(reference):
        if item["valid"]:
            entry = modules[f"Trial{index}"]
            entry["case"] = item["name"]
            count = len(item["dependencies"])
            if (entry["skipped"] or entry["declarationsChecked"] != count or
                    entry["agreementGrounds"] != {"body-checked-against-declared-type": count}):
                result["allTrialBodiesChecked"] = False
    (out / "kernel.json").write_text(json.dumps(result, indent=2))
    for name, entry in sorted(modules.items()):
        print(name, entry["agreementGrounds"])
    if not result["allTrialBodiesChecked"]:
        raise RuntimeError("Incomplete checking of the generated proof bodies")
    return result


def explicit_axiom(fln, lean, out):
    # Type correctness permits declared axioms. Tessera has a stricter policy.
    path = out / "Explicit.lean"
    path.write_text("prelude\naxiom unexpected (P : Prop) : P\n"
                    "theorem useUnexpected (P : Prop) : P := unexpected P\n"
                    "#print axioms useUnexpected\n")
    code, text, _ = invoke([lean, "-DwarningAsError=true", "-o", "Explicit.olean", path.name], out)
    if code != 0 or "depends on axioms: [unexpected]" not in text:
        raise RuntimeError(text[:500])
    code, text, _ = invoke([fln, "check-olean", "--json", "--policy", "release",
                            "Explicit.olean"], out)
    (out / "explicit.json").write_text(text)
    print("Module with unapproved axiom: exit", code)


def source_case(fln, out, src, env, item):
    """Check exactly the named declarations, without the axiom-print commands."""
    name = item["name"]
    source = (out / f"{name}.lean").read_text().split("#print axioms")[0]
    (src / f"{name}.lean").write_text(source)
    code, text, ms = invoke([fln, "check-source", "--json", "--jobs", "6",
                             "--max-bytes", "2147483648", name + ".lean"],
                            src, extra_env=env, timeout=300)
    try:
        info = json.loads(text)
    except ValueError:
        info = {"detail": text[:1000]}
    return dict(code=code, ms=ms, result=info)


def source_status(item, row, matched):
    info = row["result"]
    if row["code"] == 0:
        if not item["valid"]:
            return "negative exited zero"
        if (info.get("authority") is True and info.get("outcome") == "complete"
                and info.get("theorems") == len(item["dependencies"])
                and info.get("axioms") == 0 and info.get("sorryDeclarations") == 0):
            return "accepted declarations"
        return "incomplete evidence"
    if item["valid"]:
        return "unsupported"
    parent = item["name"].split(".")[0] if "." in item["name"] else "identity"
    if (parent in matched and row["code"] == 1 and info.get("outcome") == "elaboration"
            and info.get("authority") is False):
        return "elaboration refused; inspect"
    return "inconclusive"


def native(fln, lean, root, out, reference, jobs):
    compile_plans(lean, out, reference)
    explicit_axiom(fln, lean, out)
    lib = root / "lib/lean"
    src = out / "native"
    src.mkdir()
    env = {"LEAN_SYSROOT": str(root),
           "LEAN_PATH": os.pathsep.join(map(str, [out / "plans", lib])),
           "FLN_IMPORT_REUSE_DIR": str(src / "imports")}
    flags = ["--json", "--jobs", "8", "--max-bytes", "2147483648"]
    report = {}
    matched = set()
    def run(item):
        return source_case(fln, out, src, env, item)

    # Run the first importing case alone to populate the native import cache.
    groups = [reference[:4], reference[4:]]
    with ThreadPoolExecutor(max_workers=jobs) as pool:
        for group in groups:
            for item, row in zip(group, pool.map(run, group)):
                name = item["name"]
                row["status"] = source_status(item, row, matched)
                if row["status"] == "accepted declarations":
                    matched.add(name)
                report[name] = row
                print(name, row["status"], row["ms"], flush=True)
                (out / "native.json").write_text(json.dumps(report, indent=2))
    final = reference[-1]
    solo = run(final)
    solo["status"] = source_status(final, solo, matched)
    (out / "single.json").write_text(json.dumps(solo, indent=2))
    print("Standalone repeat", final["name"], solo["status"], solo["ms"], "ms")
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        staged = Path(tmp) / "closure"
        closure(out / "plans", lib, staged)
        check = [fln, "check-olean", *flags, "--policy", "release"]
        code, text, ms = invoke([*check, "--receipts", "receipts.jsonl", staged],
                                out, extra_env=env, timeout=600)
        (out / "kernel.log").write_text(text)
        print("Compiled closure:", code, ms, "ms")
        if code != 0:
            raise RuntimeError(text[:500])
        original = report_kernel(out, text, ms)
        code, text, ms = invoke([*check, "--verify-receipts", "receipts.jsonl", staged],
                                out, extra_env=env, timeout=600)
        (out / "replay.log").write_text(text)
        print("Receipt replay:", code, ms, "ms")
        if code != 0:
            raise RuntimeError(text[:500])
        replay = json.loads(text)
        if (replay.get("outcome") != "complete" or replay.get("authority") is not True
                or replay["receipts"]["coverage"]["verified"] is not True
                or replay["modulesChecked"] != original["modulesChecked"]
                or replay["declarationsChecked"] != original["declarationsChecked"]):
            raise RuntimeError("Incomplete receipt replay")


def baseline(lean, tessera, directory):
    shutil.copyfile(HERE / "StableTop.lean", directory / "StableTop.lean")
    code, text, ms = invoke([lean, "-DwarningAsError=true", "-o", "StableTop.olean",
                             "StableTop.lean"], directory)
    if code != 0 or not (directory / "StableTop.olean").is_file():
        raise RuntimeError(text[:1000])
    print(f"Upstream StableTop build: {ms} ms")
    results = []
    for name, valid, source in corpus(tessera, directory):
        path = directory / f"{name}.lean"
        path.write_text(source)
        code, text, ms = invoke([lean, "-DwarningAsError=true", path.name], directory)
        deps = dependencies(text)
        if valid:
            if code != 0 or len(deps) != source.count("#print axioms"):
                raise RuntimeError((name, text[:500]))
            if not all(set(values) <= ALLOWED for values in deps.values()):
                raise RuntimeError((name, deps))
        else:
            if code != 1 or "error" not in text.lower():
                raise RuntimeError((name, code, text[:500]))
        results.append(dict(name=name, valid=valid, ms=ms, dependencies=deps))
    edits = [r["ms"] for r in results if r["name"].startswith("edit")]
    print(f"Upstream: {sum(r['valid'] for r in results)} accepted, "
          f"{sum(not r['valid'] for r in results)} rejected; "
          f"median standalone edit {statistics.median(edits)} ms")
    (directory / "reference.json").write_text(json.dumps(results, indent=2))
    return results


def standalone(binary, directory, reference, env):
    """Failure on a negative case counts only with its positive control."""
    results = {}
    for item in reference:
        name = item["name"]
        path = directory / f"{name}.lean"
        code, text, ms = invoke([binary, "-DwarningAsError=true", path.name], directory, extra_env=env)
        deps = dependencies(text)
        if code == 0:
            if not item["valid"]:
                status = "negative exited zero"
            elif deps != item["dependencies"]:
                status = "missing or different evidence"
            else:
                status = "matched"
        elif item["valid"]:
            status = "unsupported"
        else:
            parent = name.split(".")[0] if "." in name else "identity"
            if (results[parent]["status"] == "matched" and code == 1
                    and "error" in text.lower() and path.name in text):
                status = "diagnostic; inspect"
            else:
                status = "inconclusive"
        results[name] = dict(status=status, code=code, ms=ms, dependencies=deps,
                             diagnostic=text[:1500])
    return results


def compare(binary, out, reference, root):
    # Never let the candidate overwrite the upstream evidence or output paths.
    work = out / "candidate"
    work.mkdir()
    for path in out.glob("*.lean"):
        shutil.copyfile(path, work / path.name)
    env = {"LEAN_SYSROOT": str(root), "LEAN_PATH": os.pathsep.join(map(str, [work, root / "lib/lean"])),
           "FLN_IMPORT_REUSE_DIR": str(work / "imports")}
    code, text, ms = invoke([binary, "-DwarningAsError=true", "-o", "StableTop.olean",
                             "StableTop.lean"], work, extra_env=env)
    built = code == 0 and (work / "StableTop.olean").is_file()
    summary = {"module_build": {"code": code, "produced": built, "ms": ms,
                                "diagnostic": text[:1500]}}
    print(f"Candidate built module: {built} ({ms} ms)")
    if not built:
        shutil.copyfile(out / "StableTop.olean", work / "StableTop.olean")
    summary["source"] = standalone(binary, work, reference, env)
    summary["worker"] = asyncio.run(session(binary, work, reference, env))
    for group in (True, False):
        counts = {}
        for entry in reference:
            if entry["valid"] == group:
                status = summary["source"][entry["name"]]["status"]
                counts[status] = counts.get(status, 0) + 1
        print("Valid:" if group else "Negative:", counts)
    print("Candidate worker:", summary["worker"]["status"])
    (out / "candidate.json").write_text(json.dumps(summary, indent=2))


async def session(binary, directory, reference, extra_env=None):
    """One request at a time, including valid edits following rejected ones."""
    start = time.monotonic()
    process = await asyncio.create_subprocess_exec(
        binary, "--run", str(HERE / "Worker.lean"), cwd=directory,
        env={**os.environ, "LEAN_PATH": str(directory), **(extra_env or {})},
        stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.DEVNULL, limit=4*1024*1024,
    )
    try:
        line = await asyncio.wait_for(process.stdout.readline(), 30)
        if line.strip() != b"ready":
            return {"status": "no handshake", "detail": line.decode(errors="replace")[:200]}
        startup = round((time.monotonic() - start) * 1000, 2)
        times = []
        for item in reference:
            name = item["name"]
            source = (directory / f"{name}.lean").read_text()
            body = source.removeprefix("import StableTop\n").split("#print axioms")[0]
            body = body.replace("trialProof", "tesseraProof")
            start = time.monotonic()
            process.stdin.write((json.dumps(body, ensure_ascii=False) + "\n").encode())
            await process.stdin.drain()
            line = await asyncio.wait_for(process.stdout.readline(), 30)
            elapsed = round((time.monotonic() - start)*1000, 2)
            result = json.loads(line)
            if result.get("ok") is not item["valid"]:
                return {"status": "verdict mismatch", "case": name}
            if item["valid"]:
                for rule, expected in item["dependencies"].items():
                    actual = result["rules"][rule.replace("trialProof", "tesseraProof")]
                    if sorted(actual) != expected:
                        return {"status": "axiom mismatch", "case": name}
            if name.startswith("edit"):
                times.append(elapsed)
        return {"status": "matched", "startup_ms": startup, "edit_ms": times,
                "median_ms": statistics.median(times)}
    except (TimeoutError, OSError, ValueError, KeyError, TypeError, AttributeError) as exc:
        return {"status": "protocol failed", "detail": str(exc)[:200]}
    finally:
        if process.returncode is None:
            try:
                process.kill()
            except ProcessLookupError:
                pass
        await process.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lean", default="lean")
    parser.add_argument("--candidate", type=Path, help="optional Lean-compatible executable")
    parser.add_argument("--fln", type=Path, help="also probe native source and compiled checks")
    parser.add_argument("--source-jobs", type=int, default=1, choices=range(1, 5),
                        help="concurrent native processes (six jobs per process)")
    parser.add_argument("--tessera", type=Path, default=ROOT / "target/release/tessera")
    parser.add_argument("--out", type=Path, required=True, help="new directory for results")
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir()
    lean = shutil.which(args.lean)
    if not lean or "version 4.36.0," not in subprocess.check_output([lean, "--version"], text=True):
        raise SystemExit("Need upstream Lean 4.36.0")
    results = baseline(lean, args.tessera.resolve(), out)
    worker = asyncio.run(session(lean, out, results))
    print("Upstream session:", worker)
    if worker["status"] != "matched":
        raise SystemExit("Worker failed reference controls")
    (out / "worker.json").write_text(json.dumps(worker, indent=2))
    root = Path(subprocess.check_output([lean, "--print-prefix"], text=True).strip())
    if args.candidate:
        compare(args.candidate.resolve(strict=True), out, results, root)
    if args.fln:
        native(args.fln.resolve(strict=True), lean, root, out, results, args.source_jobs)


if __name__ == "__main__":
    main()

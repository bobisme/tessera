"""Black-box Lean compatibility trial. No verdict enters the Tessera cache."""

import argparse
import asyncio
import json
import os
from pathlib import Path
import re
import shutil
import statistics
import subprocess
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
            tessera, "synth", ROOT / f"examples/{name}.spec", "--source", "--no-lean"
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
    assert names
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
            assert plan.count(before) == 1, (label, before)
            yield f"{name}.{label}", False, plan.replace(before, after)
    for k in range(4, 9):
        header = (ROOT / "examples/smallest-three.spec").read_text().replace("3", str(k))
        path = directory / "edit.tes"
        path.write_text(subprocess.check_output(
            [tessera, "synth", "-", "--no-lean", "--source"], input=header, text=True
        ))
        yield f"edit{k}", True, named(subprocess.check_output(
            [tessera, "plan", path, "--lean"], text=True
        ))


def invoke(cmd, cwd, **kwargs):
    start = time.monotonic()
    try:
        proc = subprocess.run(cmd, cwd=cwd, env={**os.environ, "LEAN_PATH": str(cwd)},
                              text=True, capture_output=True, timeout=60, **kwargs)
    except subprocess.TimeoutExpired:
        return None, "timeout", 60000
    return proc.returncode, proc.stdout + proc.stderr, round((time.monotonic() - start) * 1000, 2)


def dependencies(text):
    entries = {}
    for name, deps in re.findall(
        r"'(trialProof\d+)' (?:does not depend on any axioms|depends on axioms:\s*\[([^]]*)\])", text
    ):
        entries[name] = sorted(s.strip() for s in deps.split(",") if s.strip())
    return entries


def baseline(lean, tessera, directory):
    shutil.copyfile(HERE / "StableTop.lean", directory / "StableTop.lean")
    code, text, ms = invoke([lean, "-DwarningAsError=true", "-o", "StableTop.olean",
                             "StableTop.lean"], directory)
    if code or code is None or not (directory / "StableTop.olean").is_file():
        raise RuntimeError(text[:1000])
    print(f"Upstream StableTop build: {ms} ms")
    results = []
    for name, valid, source in corpus(tessera, directory):
        path = directory / f"{name}.lean"
        path.write_text(source)
        code, text, ms = invoke([lean, "-DwarningAsError=true", path.name], directory)
        deps = dependencies(text)
        if valid:
            assert code == 0 and len(deps) == source.count("#print axioms"), (name, text[:500])
            assert all(set(values) <= ALLOWED for values in deps.values())
        else:
            assert code == 1 and "error" in text.lower(), (name, code, text[:500])
        results.append(dict(name=name, valid=valid, ms=ms, dependencies=deps))
    edits = [r["ms"] for r in results if r["name"].startswith("edit")]
    print(f"Upstream: {sum(r['valid'] for r in results)} accepted, "
          f"{sum(not r['valid'] for r in results)} rejected; "
          f"median standalone edit {statistics.median(edits)} ms")
    (directory / "reference.json").write_text(json.dumps(results, indent=2))
    return results


async def session(binary, directory, reference):
    """One request at a time, including valid edits following rejected ones."""
    start = time.monotonic()
    process = await asyncio.create_subprocess_exec(
        binary, "--run", str(HERE / "Worker.lean"), cwd=directory,
        env={**os.environ, "LEAN_PATH": str(directory)},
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


if __name__ == "__main__":
    main()

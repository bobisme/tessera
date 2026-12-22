"""Score the three rule sets against the planted bugs, with the released tessera."""
import concurrent.futures as futures
import json
import pathlib
import re
import subprocess
import tempfile

import suggest

HERE = pathlib.Path(__file__).parent
TESSERA = "/home/bob/.cache/linear.gNvCbV/target-recq/release/tessera"
MODULES = ["report", "arguments", "summary", "csv", "text", "stats"]


def split_rules(text):
    """(shared helpers, {rule name: text})"""
    parts = re.split(r"(?m)^(?=property )", text)
    rules, helpers = {}, parts[0]
    for part in parts[1:]:
        # Anything after the property that starts in column 0 is a helper.
        lines = part.rstrip().split("\n")
        end = next((i for i, l in enumerate(lines[1:], 1) if l and not l[0].isspace()), len(lines))
        rules[re.match(r'property "(.*)"', lines[0])[1]] = "\n".join(lines[:end]) + "\n"
        helpers += "\n" + "\n".join(lines[end:]) + "\n"
    return helpers, rules


def crash_rules(name):
    module = suggest.Module(name, (HERE / "modules" / f"{name}.tes").read_text())
    rules = {}
    for f, (args, _) in module.functions.items():
        if args and all(module.drawable(a) for a in args):
            generators = ", ".join(f"in{i}: {a}" for i, a in enumerate(args))
            call = f"{f}({', '.join(f'in{i}' for i in range(len(args)))})"
            rules[f"runs {f}"] = f'property "runs {f}"\n  for {generators}\n    called ← {call}\n    assert called = called\n'
    return "", rules


def status(text, helpers, rules, seed):
    """{rule name: status}; None if the file does not load."""
    needs = "use std.seq as trialSeq\n" if "trialSeq" in helpers else ""
    with tempfile.TemporaryDirectory(dir="/dev/shm") as folder:
        file = pathlib.Path(folder) / "m.tes"
        file.write_text(needs + text + "\n" + helpers + "\n" + "\n".join(rules.values()))
        run = subprocess.run([TESSERA, "test", "m.tes", "--json", "--seed", str(seed)],
                             cwd=folder, capture_output=True, text=True, timeout=300)
        try:
            cases = json.loads(run.stdout)["cases"]
        except json.JSONDecodeError:
            return None
        return {c["id"]["declaration"]["name"]: c["status"] for c in cases}


def main():
    pool = futures.ThreadPoolExecutor(48)
    bugs = {b["id"]: b for b in json.loads((HERE / "bugs/bugs.json").read_text())}
    results, stable = {}, {}
    for name in MODULES:
        original = (HERE / "modules" / f"{name}.tes").read_text()
        sets = {
            "suggested": split_rules((HERE / f"suggested/{name}.tes").read_text()),
            "hand": split_rules((HERE / f"hand/{name}.tes").read_text()),
            "crash": crash_rules(name),
        }
        for kind, (helpers, rules) in sets.items():
            before = len(rules)
            if not rules:
                stable[name, kind] = (0, 0, 0)
                continue
            runs = list(pool.map(lambda s: status(original, helpers, rules, s), [0, 1, 2]))
            good = {r for r in rules if all(run and run.get(r) == "passed" for run in runs)}
            rules = {r: t for r, t in rules.items() if r in good}
            sets[kind] = (helpers, rules)
            more = list(pool.map(lambda s: status(original, helpers, rules, s), range(1000, 1020))) if rules else []
            held = [r for r in rules if all(run.get(r) == "passed" for run in more)]
            stable[name, kind] = (before, len(rules), len(held))
        jobs = [(b, kind, seed) for b in bugs if b.startswith(name + "-") for kind in sets for seed in (0, 1, 2)]

        def check(job):
            b, kind, seed = job
            helpers, rules = sets[kind]
            found = status((HERE / f"bugs/{b}.tes").read_text(), helpers, rules, seed) if rules else {}
            return [r for r, s in found.items() if s == "failed"] if found is not None else ["DOES NOT LOAD"]

        for job, caught in zip(jobs, pool.map(check, jobs)):
            entry = results.setdefault(job[0], {k: [] for k in sets})
            entry[job[1]] = sorted(set(entry[job[1]]) | set(caught))
    (HERE / "results.json").write_text(json.dumps(results, indent=1, ensure_ascii=False) + "\n")
    print("rules: written, pass on the original, still hold on 20 more seeds")
    for key, value in stable.items():
        print(" ", *key, value)
    print(f"{'':10} " + " ".join(f"{k:>10}" for k in ["suggested", "hand", "crash", "sugg+hand", "of"]))
    totals = [0] * 5
    for name in MODULES:
        mine = [r for b, r in results.items() if b.startswith(name + "-")]
        row = [sum(bool(r["suggested"]) for r in mine), sum(bool(r["hand"]) for r in mine), sum(bool(r["crash"]) for r in mine),
               sum(bool(r["suggested"] or r["hand"]) for r in mine), len(mine)]
        totals = [a + b for a, b in zip(totals, row)]
        print(f"{name:10} " + " ".join(f"{v:10}" for v in row))
    print(f"{'total':10} " + " ".join(f"{v:10}" for v in totals))
    for b, r in results.items():
        if not r["hand"]:
            print("hand missed", b, "| suggested:", r["suggested"], "|", bugs[b]["change"])


if __name__ == "__main__":
    main()

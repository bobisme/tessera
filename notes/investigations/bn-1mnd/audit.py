"""Check the checks. Usage: audit.py GRAPHS.jsonl RESULTS_DIR

For every accepted case: list the axioms its proof uses, then damage one kept
number's merge at a time and see whether the splits and Lean notice."""

import json
import random
import subprocess
import sys
from pathlib import Path

import lean
import trial
from search import add, bnot, num, search, tree_expr

accepted = {
    row.split("\t")[0]
    for row in (Path(sys.argv[2]) / "results.tsv").read_text().splitlines()
    if "\tfound\t" in row
}
scratch = Path("/tmp/opencode/audit.lean")


def check(text):
    scratch.write_text(text)
    done = subprocess.run(["timeout", "60", "lean", str(scratch)], capture_output=True, text=True)
    assert done.returncode != 124, "Lean timed out, which says nothing about the merge"
    return done.returncode == 0, done.stdout


axioms, damaged, by_split, by_lean, missed = set(), 0, 0, 0, []
for line in Path(sys.argv[1]).read_text().splitlines():
    item = json.loads(line)
    name = Path(item["file"]).stem
    if item["entry"] != "main" or name not in accepted:
        continue
    fold = trial.read_graph(item["graph"])
    m, found = search(fold)
    effect = {n: tree_expr(t, m.state) for n, t in found.effect.items()}
    text = lean.module(name, fold, m, found, effect)
    assert "sorry" not in text and "native_decide" not in text
    ok, out = check(text + "\n#print axioms any_grouping\n")
    assert ok, name
    axioms |= set(out.split("[")[-1].split("]")[0].replace("\n", " ").split(", "))
    pairs = trial.samples(random.Random(2), 500, 30)
    try:
        want = trial.numbers(trial.original(item["file"], "main", [a + b for a, b in pairs]))
    except RuntimeError:
        pairs = trial.samples(random.Random(2), 500, 2)
        want = trial.numbers(trial.original(item["file"], "main", [a + b for a, b in pairs]))
    for p in found.names:
        good = found.merge[p]
        found.merge[p] = bnot(good) if found.kinds[p] == "bool" else add(good, num(1))
        damaged += 1
        split = any(
            trial.answer(m, found, effect, trial.merge(found, trial.summarise(found, a), trial.summarise(found, b))) != w
            for (a, b), w in zip(pairs, want)
        )
        proof = not check(lean.module(name, fold, m, found, effect))[0]
        found.merge[p] = good
        by_split += split
        by_lean += proof
        if not proof or not split:
            missed.append(f"{name}.{p}: splits {'caught' if split else 'missed'}, Lean {'caught' if proof else 'accepted'}")
print("cases", len(accepted), "axioms", sorted(axioms))
print(f"damaged merges {damaged}: caught by splits {by_split}, by Lean {by_lean}")
print(*missed, sep="\n")

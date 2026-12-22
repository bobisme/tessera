"""List every distinct reduction in exported typed graphs. Usage: survey.py GRAPHS.jsonl"""

import collections
import json
import sys

NO_SOURCE = {"int", "bool", "product", "construct", "collection", "input"}
FILTERING = {"filter", "split", "splitLines", "unicodeSplitLiteral"}


def data_slots(g):
    """Slots that depend on an argument, on something read, or on an enclosing input."""
    steps, n = g["steps"], len(g["steps"]) + 1
    out = [False] * n
    # Slot 0 is the first argument.
    out[0] = bool(g["inputs"]) and g["inputs"][0] != "Unit"
    # A loop input depends on what the loop reads.
    feeds = {}
    for i, s in enumerate(steps):
        if s["op"] == "repeat":
            feeds[s["state"]] = feeds[s["item"]] = [s["src"], s["seed"]]
        elif s["op"] == "map":
            feeds[s["item"]] = [s["src"]]
        elif s["op"] == "tryFold":
            for a in s["arguments"]:
                feeds[a] = [s["src"], s["seed"]]
    changed = True
    while changed:
        changed = False
        for i, s in enumerate(steps):
            if out[i + 1]:
                continue
            if s["op"] == "argument" or s["effect"]:
                now = True
            else:
                reads = s["refs"] + feeds.get(i + 1, [])
                if s["op"] not in NO_SOURCE and s.get("name") not in ("literal", "callback argument"):
                    reads.append(s["src"])
                now = any(out[r] for r in reads if r is not None)
            if now:
                out[i + 1] = changed = True
    return out


def reductions(g):
    steps, kinds = g["steps"], g["kinds"]
    for i, s in enumerate(steps):
        what = None
        if s["op"] == "repeat" and s["kind"] in ("Fold", "SegmentReduce"):
            what, state = s["kind"], kinds[s["seed"]]
        elif s["op"] == "tryFold":
            what, state = "tryFold", kinds[s["seed"]]
        elif s["op"] in ("other", "call") and s["name"] in ("parSum", "sum", "product"):
            what, state = s["name"], kinds[i + 1]
        elif s["op"] == "call" and s["name"] in ("frequencies", "groupEntries"):
            what, state = s["name"], kinds[i + 1]
        elif s["op"] == "call" and s["name"] == "length" and s["src"]:
            of = steps[s["src"] - 1]
            if of.get("name") in FILTERING:
                what, state = f"length of {of['name']}", "Int"
        if what:
            yield i, what, state


def survey(path):
    """at -> (what, state, element, data, file entry, graph, step)"""
    found, failed, skipped = {}, [], collections.Counter()
    for line in open(path):
        d = json.loads(line)
        g = d["graph"]
        if "error" in g:
            failed.append((d["file"], d["entry"], g["error"].splitlines()[0]))
            continue
        data = data_slots(g)
        for s in g["steps"]:
            if s["op"] == "repeat" and s["kind"] not in ("Fold", "SegmentReduce"):
                skipped[s["kind"], s["at"]] += 1
        for i, what, state in reductions(g):
            s = g["steps"][i]
            row = (what, state, g["kinds"][s["src"]], data[s["src"]], f"{d['file']} {d['entry']}", g, i)
            old = found.get((s["at"], what, state))
            if old is None or (row[3], -len(g["steps"])) > (old[3], -len(old[5]["steps"])):
                found[s["at"], what, state] = row
    return found, failed, skipped


if __name__ == "__main__":
    found, failed, skipped = survey(sys.argv[1])
    print(len(found), "distinct reductions;", len(failed), "definitions do not compile")
    print("other loops:", collections.Counter(k for k, _ in skipped))
    for (at, what, state), row in sorted(found.items()):
        print("data " if row[3] else "fixed", at.replace("tessera-std:/0.1.0/1", "std"), what, state[:70], "<-", row[2][:60], "|", row[4])

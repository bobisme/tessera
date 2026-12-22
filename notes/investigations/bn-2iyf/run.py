"""Read, search and prove every reduction. Usage: run.py GRAPHS.jsonl RESULTS_DIR [FILTER]"""

import multiprocessing
import re
import subprocess
import sys
import time
from pathlib import Path

import survey
from reader import Decline, Unread, read
import proof
from search import search, tree_expr

SECONDS = 60


def size(e):
    return len(str(e))


def attempt(graph, at, what, path, reply):
    """Try facts as opaque as possible, then again with their arithmetic."""
    sys.setrecursionlimit(100000)
    best = None
    for concrete in (False, True):
        begin = time.perf_counter()
        try:
            fold = read(graph, at, what, concrete)
            m, found = search(fold)
        except Unread as e:
            best = best or ("unread", "-", 0, str(e))
            continue
        except Decline as e:
            if best is None or best[0] == "unread":
                best = ("declined", "-", 0, str(e))
            continue
        except Exception as e:
            best = ("crashed", "-", 0, f"{type(e).__name__}: {e}")
            continue
        ms = (time.perf_counter() - begin) * 1000
        effect = {n: tree_expr(t, m.state) for n, t in found.effect.items()}
        path.write_text(proof.module(path.stem, fold, m, found, effect))
        done = subprocess.run(["timeout", "120", "lean", "-DwarningAsError=true", str(path)], capture_output=True, text=True)
        kept = ", ".join(f"{k} := {e}" for k, e in found.push.items())
        if done.returncode == 0:
            reply.put(("found per key" if fold.keyed else "found", found.size, ms, kept))
            return
        path.with_suffix(".log").write_text(done.stdout + done.stderr)
        best = ("unproved", found.size, ms, kept)
    reply.put(best)


def main():
    out = Path(sys.argv[2])
    out.mkdir(parents=True, exist_ok=True)
    found, failed, skipped = survey.survey(sys.argv[1])
    rows = ["place\treduction\tstate\tsource\toutcome\tkept\tms\tdetail"]
    for (at, what, state), row in sorted(found.items()):
        at = at.replace("tessera-std:/0.1.0/1", "std").split("merge-stats/")[-1].replace(":line ", ":")
        if len(sys.argv) > 3 and sys.argv[3] not in at:
            continue
        reply = multiprocessing.Queue()
        path = out / (re.sub(r"\W+", "_", f"{at}_{what}_{len(rows)}") + ".lean")
        job = multiprocessing.Process(target=attempt, args=(row[5], row[6], what, path, reply))
        job.start()
        try:
            outcome = reply.get(timeout=SECONDS * 5)
        except Exception:
            outcome = ("timeout", "-", 0, "")
        job.terminate()
        job.join()
        if not outcome[0].startswith("found"):
            path.unlink(missing_ok=True)
        clean = re.sub(r"@\S*?/([\w-]+)\.tes", "", state)[:60]
        rows.append("\t".join([at, what, clean, "data" if row[3] else "fixed", outcome[0], str(outcome[1]), f"{outcome[2]:.0f}", outcome[3][:300]]))
        print(rows[-1][:260], flush=True)
    if len(sys.argv) < 4:
        (out / "results.tsv").write_text("\n".join(rows) + "\n")


if __name__ == "__main__":
    main()

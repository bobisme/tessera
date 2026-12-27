"""scanrun.py [NAME...]: programs with large Ints and the real table and scan, against `tessera run`. Each runs with a scan before
every new entry, and no number is used twice, so the first use of a freed entry stops the program (exit 99)."""
import os, subprocess, sys
W = "/home/bob/src/tessera/target/review/wide-native/"
ROOT = "/home/bob/src/tessera/.maw/workspaces/int-scan/"
T = ROOT + "target/release/tessera"
D = W + "scan/"
os.makedirs(D, exist_ok=True)
MIN = "(0 - 9223372036854775807 - 1)"
P = {
    "product": ("main(n: Int) → Int ← product(1..=n)\n", [20, 21, 60], []),
    "digits": ("use std.math (remainder)\ngrow(n) ← fold((s, i) ↦ s × 3 + i, 1, 1..=n)\nmain(n: Int) → (Int, Int, Bool, String) ←\n  big ← grow(n)\n  (quotient(big, 1000000007), remainder(big, 1000000007), big > 1000, f\"{big}\")\n", [39, 40, 500], []),
    "items": ("main(n: Int) → Seq Int ← map(i ↦ product(1..=i), 18..=n)\n", [20, 60], []),
    "table": ("main(n: Int) → Map Int Int ← mapFromEntries(map(i ↦ (product(1..=i), i), 18..=n))\n", [20, 60], []),
    "sorted": ("main(n: Int) → Seq Int ← sort(map(i ↦ product(1..=remainder2(i, n)) - 5 × i, 1..=n))\nremainder2(a, b) ← a × 7 - quotient(a × 7, b) × b\n", [20, 40], []),
    "nested": ("main(n: Int) → Map String (Seq Int) ← mapFromEntries(map(i ↦ (f\"k{i}\", map(j ↦ product(1..=i) + j, 1..=3)), 18..=n))\n", [20, 40], []),
    "records": ("type Row ← ⟨name: String ∥ big: Int ∥ many: Seq Int⟩\nmain(n: Int) → Seq Row ← map(i ↦ ⟨name: f\"r{i}\" ∥ big: product(1..=i) ∥ many: [i, product(1..=i) × 3]⟩, 18..=n)\n", [20, 40], []),
    # A true value in the band, before the first crossing, in a list, and as a constant.
    "lowest": (f"main(n: Int) → (Int, Seq Int, Int) ←\n  low ← {MIN} + n - n\n  list ← map(i ↦ low + i, 0..=5)\n  big ← product(1..=n)\n  (low, map(x ↦ x + big - big, list), sum(list) + big)\n", [20, 30], []),
    "lowest later": (f"main(n: Int) → (Int, Bool, Int) ←\n  big ← product(1..=n)\n  low ← {MIN}\n  (low + big - big, low + big - big = low, low + n - n)\n", [20, 30], []),
    "many": ("main(n: Int) → Int ← fold((s, i) ↦ s + quotient(s × 7, 5) + i, 1, 1..=n)\n", [100, 400], []),
    "keep some": ("main(n: Int) → Seq Int ← filter(x ↦ x > 0, map(i ↦ product(1..=i) - 1, 1..=n))\n", [100], []),
    "recursion": ("add(xs: Seq Int, big: Int) → Int ← match xs\n  [] → big\n  [x, ..rest] → x × 3 + add(rest, big × 7)\nmain(n: Int) → Int ← add(map(i ↦ i, 1..=n), 5)\n", [10, 40], []),
    "tree": ("type Tree ← Leaf(Int) | Node(Tree, Tree)\nbuild(xs: Seq Int, x: Int) → Tree ← match xs\n  [] → Leaf(x)\n  [y, ..rest] → Node(build(rest, x × 3000 + y), build(rest, x × 5000 - y))\ntotal(t: Tree) → Int ← match t\n  Leaf(x) → x\n  Node(a, b) → total(a) + total(b)\nmain(n: Int) → Int ← total(build(map(i ↦ i, 1..=n), 7))\n", [3, 8], []),
    "prints": ("use std.io (printOrFail as print)\nstep(s, i) ←\n  next ← s × (i + 1) + 1\n  _ ← print(f\"{i}: {next}\")\n  next\nmain(n: Int) → () ← print(f\"last {fold(step, 1, 1..=n)}\")\n", [17, 40], ["--stdout"]),
    "json": ("main(n: Int) → String ← serializeSorted (mapFromEntries(map(i ↦ (product(1..=i), [i, product(1..=i)]), 18..=n)))\n", [20, 30], []),
}
# True values of the band in every place that a program has, then a crossing, then all of them are read.
LOW = "low(n: Int) → Int ← 0 - 9223372036854775807 - 1 + n - n\n"
Q = {
    "low map": (LOW + "main(n: Int) → (Map Int Int, Int, Map Int Int) ←\n  m ← mapFromEntries(map(i ↦ (low(n) + i, low(n) + 2 × i), 0..=40))\n  big ← product(1..=n)\n  (m, big, mapFromEntries(map(i ↦ (low(n) + i + big - big, 2 × big), 0..=40)))\n", [3, 30], []),
    "low find": ("use std.collections (mapLookup)\n" + LOW + "main(n: Int) → (Seq (Option Int), Int) ←\n  m ← mapFromEntries(map(i ↦ (low(n) + 3 × i, i), 0..=60))\n  big ← product(1..=n)\n  (map(i ↦ mapLookup(low(n) + i + big - big, m), 0..=9), big)\n", [3, 30], []),
    "low set": (LOW + "main(n: Int) → (Set Int, Int, Seq Bool) ←\n  s ← setFromItems(map(i ↦ low(n) + 2 × i, 0..=30))\n  big ← product(1..=n)\n  (s, big, map(i ↦ containsKey(low(n) + i + big - big, s), 0..=9))\n", [3, 30], []),
    "low records": (LOW + "type Row ← ⟨name: String ∥ a: Int ∥ many: Seq Int ∥ maybe: Option Int⟩\nmain(n: Int) → (Seq Row, Int, Int) ←\n  rows ← map(i ↦ ⟨name: f\"r{i}xyz\" ∥ a: low(n) + i ∥ many: map(j ↦ low(n) + 100 × i + j, 0..=i) ∥ maybe: if i > 2 then Some(low(n) + 1000 + i) else None()⟩, 0..=9)\n  big ← product(1..=n)\n  (rows, big, sum(map(r ↦ r.a + sum(r.many), rows)) + big)\n", [3, 30], []),
    "low nested map": (LOW + "main(n: Int) → (Map String (Map Int (Seq Int)), Int) ←\n  m ← mapFromEntries(map(i ↦ (f\"key {i}\", mapFromEntries(map(j ↦ (low(n) + j, [low(n) + i, low(n) + 50 + j]), 0..=i))), 0..=6))\n  big ← product(1..=n)\n  (m, big)\n", [3, 30], []),
    "low tree": (LOW + "type Tree ← Leaf(Int) | Node(Tree, Int, Tree)\nbuild(xs: Seq Int, x: Int) → Tree ← match xs\n  [] → Leaf(x)\n  [y, ..rest] → Node(build(rest, x + y), x, build(rest, x + 2 × y))\ntotal(t: Tree, by: Int) → Int ← match t\n  Leaf(x) → x × by\n  Node(a, x, b) → total(a, by) + x + total(b, by)\nmain(n: Int) → (Int, Int) ←\n  tree ← build(map(i ↦ i, 1..=6), low(n))\n  big ← product(1..=n)\n  (big, total(tree, big))\n", [3, 30], []),
    # The crossing happens deep in a recursion, whose callers hold true values.
    "low frames": (LOW + "deep(xs: Seq Int, x: Int, big: Int) → (Int, Int) ← match xs\n  [] → (big × big, x)\n  [y, ..rest] →\n    own ← map(j ↦ x + j, 0..=y)\n    (a, b) ← deep(rest, x + y, big × 9)\n    (a + own[y], b + x + own[0])\nmain(n: Int) → (Int, Int) ← deep(map(i ↦ i, 1..=n), low(n), 3)\n", [5, 24], []),
    "low captures": (LOW + "main(n: Int) → (Seq Int, Int) ←\n  a ← low(n)\n  fs ← map(i ↦ a + i, 0..=20)\n  add ← x ↦ x + a + fs[3]\n  big ← product(1..=n)\n  (map(i ↦ add(big + i), 0..=5), big)\n", [3, 30], []),
    "low floats": (LOW + "main(n: Int, x: F64) → (Seq F64, Seq Int, Int) ←\n  zeros ← map(i ↦ 0.0 - x × 0.0, 0..=20)\n  ints ← map(i ↦ low(n) + i, 0..=20)\n  big ← product(1..=n)\n  (zeros, map(i ↦ i + big, ints), big)\n", ["3, 1.5", "30, 1.5"], []),
    "low input": ("main(xs: Seq Int, n: Int) → (Seq Int, Int, Seq Int) ←\n  big ← product(1..=n)\n  (xs, big, map(x ↦ x + big - big, xs))\n", ["[-9223372036854775808, -9223372036854775700, -9223372032559808513, -9223372032559808512, 5], 3", "[-9223372036854775808, -9223372036854775700, -9223372032559808513, -9223372032559808512, 5], 30"], []),
    "low sums": (LOW + "main(n: Int) → (Int, Int, Int) ←\n  xs ← map(i ↦ low(n) + i × 1000, 0..=5000)\n  big ← product(1..=n)\n  (sum(map(x ↦ quotient(x, 5001), xs)), big, sum(map(x ↦ x + big, xs)))\n", [3, 30], []),
}
Q |= {
    # A block of its own mapping, and one that has grown there.
    "low large": (LOW + "main(n: Int) → (Int, Int, Int) ←\n  xs ← map(i ↦ low(n) + i, 0..=6000000)\n  big ← product(1..=n)\n  (xs[5999999] + big - big, big, length(filter(x ↦ x + big > big - 9223372036854775000, xs)))\n", [3, 30], []),
    # Constants of the band in code that runs only behind the crossing.
    "low constants": ("main(n: Int) → (Int, Seq Int, Int) ←\n  big ← product(1..=n)\n  xs ← map(i ↦ big + i, 0..=190)\n  (-9223372036854775700, [-9223372036854775701, n, -9223372036854775702], sum(xs) + (-9223372036854775703))\n", [3, 30], []),
}
TASKS = "use std.task\n" + LOW + "type Job ← ⟨id: Int ∥ value: Int ∥ more: Seq Int⟩\nzero() : () → Job ← ⟨id: 0 ∥ value: 0 ∥ more: []⟩\n"
Q |= {
    # The parent goes over while a child holds true values, and true values wait in a channel.
    "low channel": (TASKS + "produce(sender, n, unit) ←\n  jobs ← map(i ↦ ⟨id: i ∥ value: low(n) + i ∥ more: map(k ↦ low(n) + 100 + i + k, 0..=i)⟩, 0..=9)\n  _ ← map(j ↦ task.send(sender, j), jobs)\n  _ ← task.closeSend(sender)\n  length(jobs)\nworth(big, r) ← match r\n  None → 0\n  Some(j) → j.value + big + sum(j.more)\nrun(n, unit) ←\n  c ← task.channel(4, zero())\n  p ← task.spawn(produce(c.sender, n), [])\n  first ← task.receive(c.receiver)\n  big ← product(1..=n)\n  rest ← map(_ ↦ task.receive(c.receiver), 0..=9)\n  (first, big, rest, map(worth(big), rest), task.join(p))\nmain(n: Int) → (Option Job, Int, Seq (Option Job), Seq Int, Option Int) ← task.scope(run(n))\n", [3, 30], []),
    # The child goes over while its parent waits with true values in its frame.
    "low child": (TASKS + "work(sender, n, held, unit) ←\n  big ← product(1..=n)\n  _ ← task.send(sender, ⟨id: 1 ∥ value: big ∥ more: map(x ↦ x + big, held)⟩)\n  _ ← task.send(sender, ⟨id: 2 ∥ value: low(n) ∥ more: held⟩)\n  _ ← task.closeSend(sender)\n  big × 2\nrun(n, unit) ←\n  a ← low(n) + 7\n  own ← map(i ↦ low(n) + i, 0..=9)\n  c ← task.channel(1, zero())\n  p ← task.spawn(work(c.sender, n, map(x ↦ x + 20, own)), [])\n  one ← task.receive(c.receiver)\n  two ← task.receive(c.receiver)\n  three ← task.receive(c.receiver)\n  (a, own, one, two, three, task.join(p), a + sum(own))\nmain(n: Int) → (Int, Seq Int, Option Job, Option Job, Option Job, Option Int, Int) ← task.scope(run(n))\n", [3, 30], []),
    # Several tasks, each with its own true values, go over one after another.
    "low concurrent": (TASKS + "work(n, own, i) ←\n  big ← product(1..=n + i)\n  (big, own[i] + big, own[i])\nmain(n: Int) → Seq (Int, Int, Int) ←\n  own ← map(i ↦ low(n) + i, 0..=9)\n  task.mapConcurrent(3, work(n, own), [0, 1, 2, 3, 4, 5], [])\n", [3, 18, 30], []),
    "low bracket": ("use std.io (printOrFail as print)\n" + TASKS + "body(n, own) ←\n  big ← product(1..=n)\n  _ ← print(f\"body {big} {own[2]}\")\n  big + own[1]\nrelease(own, outcome) ← print(f\"released {own[0]} {own[3]} {sum(own)}\")\nmain(n: Int) → (Int, Int) ←\n  own ← map(i ↦ low(n) + i, 0..=9)\n  got ← task.bracket(own, xs ↦ body(n, xs), release)\n  (got, own[4])\n", [3, 30], ["--stdout"]),
}
if "low" in sys.argv: P = Q; sys.argv.remove("low")
only = [a for a in sys.argv[1:] if "=" not in a]
OMIT = [a[5:] for a in sys.argv[1:] if a.startswith("omit=")]
def go(cmd, text, scan=""):
    env = dict(os.environ, TESSERA_SCAN=scan) if scan else dict(os.environ)
    try:
        r = subprocess.run(["taskset", "-c", "20-23", *cmd], input=text, capture_output=True, text=True, env=env, timeout=600)
    except subprocess.TimeoutExpired:
        return (124, "", "timeout")
    return (r.returncode, r.stdout, r.stderr)
if __name__ == "__main__":
    bad = 0
    for name, (source, inputs, extra) in P.items():
        if only and name.replace(" ","-") not in only: continue
        exe = D + name.replace(" ", "-")
        open(exe + ".tes", "w").write(source)
        if os.path.exists(exe): os.unlink(exe)
        r = subprocess.run([T, "build", exe + ".tes", "-o", exe, *os.environ.get("BUILD", "").split()], capture_output=True, text=True, env=dict(os.environ, WIDE_TRIAL=os.environ.get("WIDE_TRIAL", "apart,real")))
        if r.returncode:
            print(name, "NOT BUILT", r.stderr[-300:]); bad += 1; continue
        for n in inputs:
            want = go([T, "run", exe + ".tes", "-", *extra], f"[{n}]")
            for scan in [f"keep,stats,omit={o}" for o in OMIT] or [os.environ.get("SCAN", "always,poison,stats")]:
                got = go([exe, *extra], f"[{n}]", scan)
                same = got[:2] == want[:2]
                note = " ".join(l for l in got[2].splitlines() if l.startswith("large:"))[-230:]
                print(f"{name:13}{str(n)[-9:]:9} {scan[11:]:16} {'same' if same else 'DIFFERENT'} {note if same else (got[0], got[1][:60], got[2][-90:]) if OMIT else (got, want)}"[:330], flush=True)
                bad += not same
    print("different:", bad)

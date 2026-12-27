"""drive.py: programs whose Ints outgrow 64 bits, in native code that goes over to its general copy, against `tessera run`."""
import os, subprocess, sys
D = os.path.dirname(os.path.abspath(__file__)) + "/"
T = "/home/bob/src/tessera/.maw/workspaces/wide-code/target/release/tessera"
OLD = "/home/bob/src/tessera/.maw/workspaces/array-steps/target/release/tessera"
P = {
    "product": ("main(n: Int) → Int ← product(1..=n)\n", [5, 20, 21, 30, 1000], []),
    "d1": ("main(n: Int) → String ← f\"{fold((s, i) ↦ s × 3 + i, 1, 1..=n)}\"\n", [39, 60], []),
    "d2": ("main(n: Int) → (Int, Int) ←\n  big ← fold((s, i) ↦ s × 3 + i, 1, 1..=n)\n  (big, big + 1)\n", [39, 60], []),
    "d3": ("main(n: Int) → Int ← quotient(fold((s, i) ↦ s × 3 + i, 1, 1..=n), 1000000007)\n", [39, 60], []),
    "digits": ("use std.math (remainder)\ngrow(n) ← fold((s, i) ↦ s × 3 + i, 1, 1..=n)\nmain(n: Int) → (Int, Int, Bool, String) ←\n  big ← grow(n)\n  (quotient(big, 1000000007), remainder(big, 1000000007), big > 1000, f\"{big}\")\n", [39, 40, 500], []),
    "below": ("main(n: Int) → Int ← fold((s, i) ↦ s - 4611686018427387904 - i, 0, 1..=n)\n", [1, 2, 3, 4, 9], []),
    "above": ("main(n: Int) → (Int, Int) ← fold((s, i) ↦ (s.0 + 9223372036854775807, s.1 - s.0), (1, 2), 1..=n)\n", [1, 2, 3, 4, 9], []),
    "items": ("main(n: Int) → Seq Int ← map(i ↦ product(1..=i), 18..=n)\n", [20, 24], []),
    "table": ("main(n: Int) → Map Int Int ← mapFromEntries(map(i ↦ (product(1..=i), i), 18..=n))\n", [20, 24], []),
    "prints": ("use std.io (printOrFail as print)\nstep(s, i) ←\n  next ← s × (i + 1) + 1\n  _ ← print(f\"{i}: {next}\")\n  next\nmain(n: Int) → () ← print(f\"last {fold(step, 1, 1..=n)}\")\n", [17, 22], ["--stdout"]),
}
for name, (source, inputs, extra) in P.items():
    if sys.argv[1:] and name not in sys.argv[1:]: continue
    exe = D + name
    ssa = exe + ".ssa"
    open(exe + ".tes", "w").write(source)
    for p in (exe, ssa):
        if os.path.exists(p): os.unlink(p)
    r = subprocess.run([T, "build", exe + ".tes", "-o", exe, "--dump-ssa", ssa], capture_output=True, text=True)
    if r.returncode:
        print(name, "NOT BUILT", r.stderr[:400]); continue
    subprocess.run(["python3", D + "../wide1.py", ssa], env=dict(os.environ, WIDE_OUT=D[:-1]), capture_output=True)
    os.unlink(exe)
    if os.environ.get("ALL"):
        import re
        fn, lines = -1, []
        for line in open(ssa):
            m = re.match(r"fn(\d+) ", line)
            if m: fn = int(m[1])
            lines += [f"w {fn} {v}\n" for v in re.findall(r"%(\d+): i64", line)]
        open(exe + ".set", "a").writelines(lines)
    r = subprocess.run([T, "build", exe + ".tes", "-o", exe], capture_output=True, text=True, env=dict(os.environ, WIDE_TRIAL="apart,real", WIDE_SET=exe + ".set"))
    if r.returncode:
        print(name, "NOT BUILT wide", r.stderr[-600:]); continue
    print(name, [l for l in r.stderr.splitlines() if "entries" in l])
    for i in inputs:
        a = subprocess.run([exe, "-", *extra], input=f"[{i}]", capture_output=True, text=True)
        b = subprocess.run([OLD, "run", exe + ".tes", "-", *extra], input=f"[{i}]", capture_output=True, text=True)
        same = a.stdout == b.stdout and a.returncode == b.returncode
        print("  ", i, "SAME" if same else "DIFFERENT", a.returncode, len(a.stdout), repr(a.stdout[-90:]), a.stderr[-200:], "" if same else "RUN " + repr(b.stdout[-90:]) + b.stderr[-200:])

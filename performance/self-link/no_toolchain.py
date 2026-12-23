#!/usr/bin/env python3
"""Build and run programs in a root that has no C toolchain, and time the builds.

    no_toolchain.py TESSERA RUNTIME REQUIREMENT WORK [CPU]

WORK must be new. The root holds the C library's shared objects, the compiler
and its runtime package. There is no cc, as, ld, mold, startup file or link
library in it.
"""
import os, pathlib, shutil, statistics, subprocess, sys, time

TESSERA, RT, REQ, WORK = (pathlib.Path(p).resolve() for p in sys.argv[1:5])
os.sched_setaffinity(0, {int(sys.argv[5]) if len(sys.argv) > 5 else 16})
REPO = pathlib.Path(__file__).resolve().parents[2]
LIBS = ["ld-linux-x86-64.so.2", "libc.so.6", "libm.so.6", "libgcc_s.so.1"]
WORK.mkdir(parents=True)
(WORK / "fail.tes").write_text("main(x) : Int → Int ← quotient(100, x) + 1\n")
(WORK / "math.tes").write_text("main(xs) : Vec Real n → Vec Real n ← exp xs\n")
shutil.copy(REPO / "examples/std-word-count.tes", WORK / "words.tes")
shutil.copytree(REPO / "examples/packages/tstat", WORK / "tstat")

ROOT = ["bwrap", "--unshare-all", "--die-with-parent", "--clearenv", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp",
        "--setenv", "PATH", "/t/bin"]
for lib in LIBS:
    ROOT += ["--ro-bind", os.path.realpath(f"/usr/lib/{lib}"), f"/usr/lib/{lib}"]
ROOT += ["--symlink", "usr/lib", "/lib64", "--ro-bind", TESSERA, "/t/bin/tessera", "--ro-bind", RT, "/t/runtime",
         "--ro-bind", REQ, "/t/requirement.json", "--bind", WORK, "/w", "--chdir", "/w"]


def run(*args, stdin=None):
    return subprocess.run([*ROOT, *args], capture_output=True, text=True, input=stdin)


def build(source, out, backend):
    (WORK / out).unlink(missing_ok=True)
    return ["tessera", "build", source, "-o", out, "--backend", backend, "--runtime-dir", "/t/runtime",
            "--runtime-requirement", "/t/requirement.json", "--linker", "builtin"]


def show(title, p):
    print(f"{title}: exit {p.returncode}")
    for name, text in (("out", p.stdout), ("err", p.stderr)):
        if text.strip():
            print(f"    {name}: {text.strip()[:400]}")


bad = 0
for tool in ("cc", "as", "ld", "ld.mold", "mold", "gcc", "ld.bfd"):
    bad += run(tool, "--version").returncode == 0
print("toolchain programs reachable in the root:", bad)
WORDS = '["the cat the dog a cat the"]'
(WORK / "a.csv").write_text("name,ns\na,10\na,12\na,11\nb,20\nb,22\nb,21\n")
for backend in ("cranelift", "llvm"):
    print(f"\n== {backend}")
    for source, runs in {"fail.tes": ["5", "0", "x"], "words.tes": [WORDS], "math.tes": ["[[0.0,1.0,-745.2,709.7]]"],
                         "tstat": [[*c, "--by", "name", "--value", "ns"] for c in (["summary", "a.csv"], ["summary", "missing.csv"])]}.items():
        out = f"{source.split('.')[0]}-{backend}.bin"
        flags = ["--native-effects"] if source == "tstat" else []
        p = run(*build(source, out, backend), *flags)
        if p.returncode:
            show(f"build {source}", p)
            continue
        for given in runs:
            if source == "tstat":
                show(f"tstat {' '.join(given)}", run(f"./{out}", "--fs-root=/w", "--read=a.csv", "--read=missing.csv", "--stdout", "--args", "--", *given))
                continue
            made = run(f"./{out}", stdin=given)
            show(f"{source} < {given}", made)
            reference = run("tessera", "run", source, stdin=given)
            print("    interpreter prints the same:", (made.returncode, made.stdout, made.stderr) == (reference.returncode, reference.stdout, reference.stderr))

print("\n== the same root with --linker auto")
p = run(*("auto" if a == "builtin" else a for a in build("fail.tes", "never.bin", "cranelift")))
show("build", p)
print("    executable written:", (WORK / "never.bin").exists())

print("\nload", os.getloadavg())
empty = []
for _ in range(41):
    t = time.perf_counter()
    run("/t/bin/tessera", "--help")
    empty.append((time.perf_counter() - t) * 1e3)
print(f"entering the root and starting one process: median {statistics.median(empty):.1f} ms (included below)")
for source in ("fail.tes", "words.tes"):
    for backend in ("cranelift", "llvm"):
        taken = []
        for _ in range(41):
            command = build(source, "timed.bin", backend)
            t = time.perf_counter()
            p = run(*command)
            taken.append((time.perf_counter() - t) * 1e3)
            assert p.returncode == 0, p.stderr
        taken = sorted(taken[1:])
        print(f"whole build {source:10} {backend:10} median {statistics.median(taken):6.1f} ms  p95 {taken[38]:6.1f}  min {taken[0]:6.1f}")
p = run(*build("fail.tes", "timed.bin", "cranelift"), "--build-timings")
print(p.stdout[-1500:], p.stderr[-1500:])

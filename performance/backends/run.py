"""Run from repository root. Results are tab separated; see protocol.md."""
import json
import os
from pathlib import Path
import random
import subprocess as sp
import tempfile

HERE = Path("performance/backends")
EMIT = HERE / "target/release/backend-trial"
TESS = Path("target/debug/tessera")
SOURCES = dict(sum="tests/fixtures/backends/sum-int.tes",
               squares=str(HERE / "squares.tes"),
               energy="tests/fixtures/backends/f64.tes",
               fields="examples/field-count.tes")
ENGINES = ["rust", "clif", "x64", "stock"]
ROUNDS = 5
MAX = 2**63-1


def measure(args, data=b""):
    # wait4 gives per-command peak RSS, including the largest waited-for child.
    with tempfile.TemporaryFile() as inp, tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
        inp.write(data)
        inp.seek(0)
        p = sp.run([timer, *args], stdin=inp, stdout=stdout, stderr=stderr)
        stdout.seek(0)
        stderr.seek(0)
        err, stats = stderr.read().decode().rsplit("\nMEASURE ", 1)
        elapsed, rss = map(int, stats.split())
        return elapsed, rss, p.returncode, stdout.read().decode().strip(), err.strip()


def build_step(args):
    ns, rss, status, out, err = measure(args)
    if status:
        raise RuntimeError((args, status, out, err))
    return ns, rss


def inputs(name):
    rng = random.Random(7463)
    if name == "fields":
        yield "short", "  ,a, ,bb,cat,,"
        yield "large", ",".join(rng.choice(["", " ", "user", "a b", " 17", "customer_id"]) for _ in range(8192))
        for s in ["", " ", ",", "a", "a,", ", a ,b,,,", "a  a", "x, ,y", " a,, , b "]:
            yield "edge", s
        for _ in range(40):
            yield "random", "".join(rng.choices(" a,b ,,", k=rng.randrange(128)))
    else:
        for tag, n in [("short", 16), ("large", 65536)]:
            yield tag, [rng.randrange(-100, 101) for _ in range(n)]
        for xs in [[], [0], [1, -1], [-10], [2, -5, 3]]:
            yield "edge", xs
        if name != "energy":
            for xs in [[MAX], [-MAX-1], [MAX, 1], [-MAX-1, -1], [MAX, 1, -1],
                       [3037000499], [3037000500], [3037000499, 3037000499]]:
                yield "edge", xs
        for _ in range(40):
            yield "random", [rng.randrange(-100000, 100001) for _ in range(rng.randrange(128))]


def oracle(name, xs):
    if name == "fields":
        return f"Ok({sum(bool(s.strip()) for s in xs.split(','))})"
    total = 0
    for x in xs:
        total += x if name == "sum" else x*x
        if not -MAX-1 <= total <= MAX:
            return None
    return str(total)


def run(name, xs, exe, engine, bench=False):
    stock = engine in ("stock", "interpreter")
    args = [TESS, "run", SOURCES[name], "-"] if engine == "interpreter" else [exe]
    if name == "fields":
        data = json.dumps([xs, ","]) if stock else xs
    else:
        data = " ".join(map(str, xs))
        if stock:
            args += ["--dims", f"n={len(xs)}"]
    if bench:
        args.append("--bench")
    expected = oracle(name, xs)
    ns, rss, status, out, err = measure(args, (data+"\n").encode())
    if expected is None:
        ok = status == 1 and "overflow" in err
    else:
        ok = status == 0 and out == f"⟨result: {expected}⟩"
    if not ok:
        raise RuntimeError((engine, name, xs[:40], expected, status, out[:300], err[:300]))
    return ns, rss, float(err) if bench else "-"


def rotated(i):
    return ENGINES[i % 4:] + ENGINES[:i % 4]


def trial(tmp, name, path):
    driver = tmp / f"{name}.o"
    build_step(["gcc", "-O2", "-Werror", "-Wall", "-D"+name.upper(), "-c", HERE/"driver.c", "-o", driver])
    bins = {}
    for i in range(-1, ROUNDS):
        for engine in rotated(i):
            dest = tmp / f"{name}-{engine}-{i}"
            bins[engine] = dest
            if engine == "stock":
                emit, mem = build_step([TESS, "build", "--backend", "rust", path, "-o", dest])
                link = 0
            else:
                obj = dest.with_suffix(".o")
                emit, mem = build_step([EMIT, engine, path, obj])
                link, link_mem = build_step(["gcc", driver, obj, "-o", dest])
                mem = max(mem, link_mem)
            build_step(["strip", dest])
            if i >= 0:
                print(name, engine, "build", i, emit+link, mem, dest.stat().st_size, emit, link, "-", sep="\t")
    cases = list(inputs(name))
    for _, xs in cases:
        run(name, xs, None, "interpreter")
        for engine in ENGINES:
            run(name, xs, bins[engine], engine)
    print(f"# {name} {len(cases)} cases matched oracle, interpreter and four executables", flush=True)
    for tag, xs in cases[:2]:
        for i in range(ROUNDS):
            for engine in rotated(i):
                ns, rss, _ = run(name, xs, bins[engine], engine)
                kernel = "-" if engine == "stock" else run(name, xs, bins[engine], engine, True)[2]
                print(name, engine, tag, i, ns, rss, "-", "-", "-", kernel, sep="\t", flush=True)


if __name__ == "__main__":
    if not __debug__ or len(os.sched_getaffinity(0)) != 1:
        raise SystemExit("run with assertions enabled under taskset -c CPU")
    print("program\tengine\tphase\tround\telapsed_ns\tpeak_KiB\tstripped_B\temit_ns\tlink_ns\tkernel_ns")
    with tempfile.TemporaryDirectory(dir="target") as folder:
        timer = Path(folder) / "measure"
        sp.run(["gcc", "-O2", "-Wall", "-Werror", HERE/"measure.c", "-o", timer], check=True)
        for name, path in SOURCES.items():
            trial(Path(folder), name, path)

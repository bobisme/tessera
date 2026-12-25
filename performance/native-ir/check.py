"""Run from repo root after building the two compilers. No third-party modules."""
import json
import os
from pathlib import Path
import random
import re
import subprocess as sp
import tempfile

ROOT = Path("performance/native-ir")
PROFILE = os.environ.get("TRIAL_PROFILE", "release")
TESS = Path("target") / PROFILE / "tessera"
COMPILER = ROOT / "target" / PROFILE / "native-ir"
SOURCES = {p.stem: p for p in (ROOT/"fixtures").glob("*.tes")}
SOURCES.update(sum=Path("tests/fixtures/backends/sum-int.tes"),
               squares=Path("performance/backends/squares.tes"),
               energy=Path("tests/fixtures/backends/f64.tes"),
               matmul=Path("examples/matmul.tes"))
MAX = 2**63 - 1
MIN = -MAX - 1


def payload(xs):
    return ((json.dumps([xs], ensure_ascii=False) if isinstance(xs, str)
             else " ".join(map(str, xs))) + "\n").encode()


def stock_args(name, dims):
    return ["--dims", dims] if dims and name != "filter" else []


def result(status, out, err):
    if status == 0 and out.startswith("⟨result: ") and out.endswith("⟩"):
        return json.loads(out[9:-1])
    if status == 1 and "overflow" in err:
        index = re.search("logical index ([0-9]+)", err)
        op = next((tag for tag in ("matmul product", "matmul sum", "elementwise", "sum")
                   if tag+" overflow" in err), "integer")
        return ("overflow", op, int(index[1]) if index else None)
    raise ValueError((status, out[:100], err[:250]))


def invoke(cmd, xs):
    p = sp.run(cmd, input=payload(xs), capture_output=True, timeout=10)
    return result(p.returncode, p.stdout.decode().strip(), p.stderr.decode())


def same(expected, actual):
    if isinstance(actual,float) and isinstance(expected,(int,float)):
        return float(expected)==actual
    if isinstance(expected, tuple) and isinstance(actual, tuple):
        return expected[:2] == actual[:2] and (expected[2] is None or expected[2] == actual[2])
    return expected == actual


def inputs(name, dims, width):
    rng = random.Random(734)
    if name == "text":
        yield from ["", "abc", "abcx", "e\u0301♥", "a\0bλ", "🐈"*1000, "   ", "λ\n🍐💛"]
        return
    for _ in range(12):
        yield [rng.randrange(-100, 101) for _ in range(width)]
    if not width:
        return
    yield [0]*width
    yield [MAX]*width
    yield [MIN]*width
    if name == "squares":
        yield [3037000499, 3037000499, 3037000500]
        yield [3037000499, 3037000499, 0]
    if name == "sum":
        yield [MAX, 1, -1]
        yield [MIN, -1, 1]
    if name in ("energy", "dot"):
        yield [1e308]*width
        yield [0.125*i-0.25 for i in range(width)]
    if name in ("nested", "branch"):
        yield from [[MAX, MAX-1], [MIN, MAX], [0, 4000000000], [4000000000, 0]]
    if name in ("matmul", "mat-sum") and dims == "m=1,k=3,n=1":
        yield [MAX,1,MAX,1,1,2]  # sum fails before last product
        yield [MAX,0,0,2,0,0]


def check(folder):
    cases = [(n, "n=3", 3) for n in ("sum","squares","energy","filter","fused")]
    cases += [(n, "n=0", 0) for n in ("sum","energy","filter","dot")]
    cases += [("text","",0), ("branch","",2), ("nested","",2), ("dot","n=4",8),
              ("broadcast","n=4",5)]
    for n in ("matmul","mat-sum"):
        cases.extend([(n,"m=2,k=3,n=4",18), (n,"m=1,k=3,n=1",6),
                      (n,"m=2,k=0,n=2",0)])
    # Unseen composition: no registered fixture or operation-name dispatch.
    extra = folder/"new.tes"
    extra.write_text("calc(z) : Matrix Int 1 t → Int\n  ← sum ((z + 11) × (z - 7) + z²)\n")
    SOURCES["new"] = extra
    cases.append(("new","t=7",7))
    total = 0
    stock = {}
    for i, (name, dims, width) in enumerate(cases):
        if name not in stock:
            stock[name] = folder/f"stock-{name}"
            sp.run([TESS,"build","--backend","rust",SOURCES[name],"-o",stock[name]],check=True,stdout=sp.DEVNULL)
        prefix = folder/f"case{i}"
        sp.run([COMPILER,"both",SOURCES[name],prefix,*([dims] if dims else [])], check=True)
        assert all(prefix.with_suffix(ext).stat().st_size for ext in (".ssa",".clif.txt",".ll"))
        cmd = [TESS,"run",SOURCES[name],"-",*stock_args(name,dims)]
        for xs in inputs(name,dims,width):
            expected = invoke(cmd,xs)
            reference = invoke([stock[name],*stock_args(name,dims)],xs)
            assert same(expected,reference), (name,dims,xs,expected,reference)
            actual = [invoke([prefix.with_suffix(ext)],xs) for ext in (".clif",".llvm")]
            assert actual[0] == actual[1] and same(expected,actual[0]), (name,dims,xs,expected,actual)
            total += 1
        if name == "sum" and width:
            for invalid in [b"1 2", b"1 2 3 4", b"1 2 3\0x", b"1 2 9223372036854775808"]:
                for ext in (".clif",".llvm"):
                    assert sp.run([prefix.with_suffix(ext)],input=invalid).returncode == 2
    print(f"{total} interpreter and stock comparisons passed for {len(cases)} specializations; 8 input rejections passed")
    for i, (src,dims) in enumerate([(SOURCES["sum"],""), (SOURCES["dot"],"n=999999999"),
            (SOURCES["dot"],"n=2,n=3"), (Path("examples/energy.tes"),"n=2"),
            (Path("examples/reciprocal-or-zero.tes"),"")]):
        dst=folder/f"reject{i}"
        p=sp.run([COMPILER,"clif",src,dst,*([dims] if dims else [])],capture_output=True)
        assert p.returncode==1 and not dst.exists(), (src,p)
    print("5 invalid or unsupported builds refused without an executable")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("assertions required")
    with tempfile.TemporaryDirectory(dir="target") as d:
        check(Path(d))

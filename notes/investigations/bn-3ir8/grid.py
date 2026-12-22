"""Four-path vector grid. QUICK=1 skips stock Rust builds, which dominate the time."""
import collections, json, os, pathlib, random, subprocess as s, sys, tempfile, time
from concurrent.futures import ThreadPoolExecutor

T = "target/debug/tessera"; H = pathlib.Path("/tmp/opencode/ns")
QUICK = os.environ.get("QUICK") == "1"
D = pathlib.Path(tempfile.mkdtemp(prefix="grid-", dir=H)); (D / "pkg").mkdir()
p = s.run(["target/debug/examples/native-runtime-distribution", str(D / "pkg"),
           "runtime/native_cpu/package_core_v1.c"], capture_output=True, text=True)
assert p.returncode == 0, p.stderr
(D / "req.json").write_text(p.stdout)
G = {}
V = "f(x) : Vec Int n → Vec Int n ← "
G["sort"] = V + "x → sort\n"; G["sort-rev"] = V + "x → sort → reverse\n"
G["views"] = "f(x) ←\n  y ← x → sort\n  ⟨a: y → take 0 ∥ b: y → sort ∥ c: y → reverse → sort ∥ s: sum y⟩\n"
for k in (1, 2, 3, 17, 64):
    G[f"small{k}"] = f"f(x) ← x → sort → take {k}\n"
    G[f"large{k}"] = f"f(x) ← x → sort → reverse → take {k}\n"
    G[f"top{k}"] = f"f(x) ← x → frequencies → keysByCount(desc) → take {k}\n"
    G[f"rare{k}"] = f"f(x) ← x → frequencies → keysByCount(asc) → take {k}\n"
G["rank-desc"] = "f(x) ← x → frequencies → keysByCount(desc)\n"
G["rank-asc"] = "f(x) ← x → frequencies → keysByCount(asc)\n"
M, m = 2**63 - 1, -2**63
def inputs(k):
    rng = random.Random(k); out = {"", str(M), str(m), f"{M} {m}", f"{m} {M}", f"{m} {m}", f"{M} {M} {m}", f"{m} {M} {m}", "1 oops"}
    add = lambda v: out.add(" ".join(map(str, v)))
    near = {p + d for e in range(6, 13) for p in (2**e,) for d in (-1, 0, 1)}
    near |= {32 * t + d for t in (1, 2, 3, 17, 64) for d in (-1, 0, 1)}      # where the heap takes over
    for n in sorted(set(range(71)) | near):
        wide = [rng.randrange(m, M + 1) for _ in range(n)]; few = [rng.choice([m, -3, 0, 5, M]) for _ in range(n)]
        add(wide); add([rng.randrange(-9, 9) for _ in range(n)]); add(few)
        add(sorted(wide)); add(sorted(wide, reverse=True)); add(sorted(few)); add(sorted(few, reverse=True)); add([7] * n)
        v = list(range(n)); add(v); add(v[::-1]); rng.shuffle(v); add(v)
        if n > 1:
            v = sorted(wide); v[-1], v[-2] = v[-2], v[-1]; add(v)             # a step down at the end only
            v = sorted(wide, reverse=True); v[0], v[1] = v[1], v[0]; add(v)   # and at the start only
    for bit in (1, 10, 11, 12, 21, 22, 23, 32, 33, 34, 43, 44, 45, 54, 55, 56, 62, 63, 64):
        for lo in (m, -2**bit // 2, 0, 5):                                    # spans around every digit
            for span in (2**bit - 1, 2**bit, 2**bit + 1):
                hi = min(lo + span, M); lo = max(lo, m)
                add([hi, lo, *(rng.randrange(lo, hi + 1) for _ in range(40)), hi, lo, max(lo, hi - 1)])
    return sorted(out)
def go(c, i, **e):
    q = s.run(c, input=i, capture_output=True, text=True, timeout=120, env={**os.environ, **e})
    try: return q.returncode, q.stdout, json.loads(q.stderr)
    except ValueError: return q.returncode, q.stdout, q.stderr
def known(b, w, a, n):
    """Stock names no index for indexed sums, and prints the input file name differently."""
    if b != "rust" or w[:2] != a[:2] or not isinstance(w[2], dict) or not isinstance(a[2], dict): return False
    return {**w[2], "message": 0} == {**a[2], "message": 0}
STOCK = collections.Counter()
def one(kv):
    k, text = kv; src = D / (k + ".tes"); src.write_text(text); cases = inputs(k)
    ref = {x: go([T, "run", str(src), "-", "--json"], x) for x in cases}
    cls = collections.Counter("ok" if r[0] == 0 else (r[2].get("class") if isinstance(r[2], dict) else "?" + r[2][:150]) for r in ref.values())
    out = {}
    for b, fl in ([] if QUICK else [("rust", [])]) + [("cranelift", []), ("llvm", []), ("cranelift", ["--native-fusion"]), ("llvm", ["--native-fusion"])]:
        x = D / f"{k}-{b}{len(fl)}"
        r = go([T, "build", str(src), "--backend", b, "-o", str(x), "--json", *fl] +
               ([] if b == "rust" else ["--runtime-dir", str(D / "pkg"), "--runtime-requirement", str(D / "req.json")]), "")
        if r[0]: out[x.name] = "REFUSED " + str(r[2])[-300:]; continue
        for reuse in ("0",) if b == "rust" else ("0", "1"):
            e = {} if b == "rust" else {"LD_PRELOAD": "/usr/lib/libc_malloc_debug.so", "TESSERA_NATIVE_REUSE": reuse,
                                        "GLIBC_TUNABLES": "glibc.malloc.check=3:glibc.malloc.perturb=165"}
            bad = None
            for i, w in ref.items():
                a = go([str(x), "-", "--json"] if b != "rust" else [str(x), "--json"], i, **e)
                if a != w:
                    if known(b, w, a, k): STOCK[k + ": " + a[2]["message"][-60:]] += 1; continue
                    if b == "rust" and "oops" in i: continue
                    bad = f"DIFF {i[:80]!r} want {w} got {a}"[:900]; break
            out[x.name + "/r" + reuse] = bad or "match"
    return k, len(cases), cls, out
only = set(sys.argv[1:]); tot = collections.Counter(); seen = collections.Counter(); runs = 0; t = time.time()
with ThreadPoolExecutor(8) as ex:
    for k, n, c, o in ex.map(one, ((k, v) for k, v in G.items() if not only or k in only)):
        good = set(o.values()) == {"match"}
        print(k, n, dict(c), "all match" if good else json.dumps(o, ensure_ascii=False, indent=1), flush=True)
        seen.update(c); runs += n * len(o)
        for v in o.values(): tot[v.split()[0]] += 1
print("executables", dict(tot), "oracle outcomes", dict(seen), "compared runs", runs, "seconds", round(time.time() - t))
print("stock message differences", len(STOCK), sum(STOCK.values()), list(STOCK.items())[:6])

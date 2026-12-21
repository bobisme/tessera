"""Release CLI build and resident launcher ablations. Run at repository root."""
import json
import os
from pathlib import Path
from random import Random
import shutil
from statistics import median
import subprocess as sp
import sys
import tempfile

CHAINS = {
    "scale": "main(x,k) : Vec Int n × Int → Int ← sum ((x + k) * k)\n",
    "adds": "main(x) : Vec Int n → Int ← sum (((x + x) + x) + x)\n",
}
BACKENDS = ["cranelift", "llvm"]
LOOP = """
    if std::env::var_os("TESSERA_NATIVE_REUSE_STATS").as_deref() == Some("1".as_ref()) {
        return execute();
    }
    let start = std::time::Instant::now();
    let mut count = 0u64;
    loop {
        let reply = std::hint::black_box(execute());
        count += 1;
        if count % 8 == 0 && start.elapsed().as_millis() >= 30 {
            eprintln!("RESIDENT {} {}", start.elapsed().as_nanos(), count);
            return reply;
        }
    }
"""


def package(root):
    # Keep the original source and distribution untouched.
    src = root / "runtime/native_cpu"
    shutil.copytree("runtime/native_cpu", src, ignore=shutil.ignore_patterns("target"))
    (root / "src").symlink_to(Path("src").resolve())
    arrays = src / "launcher_arrays.rs"
    text = arrays.read_text()
    begin = text.index("    let admit = |index:")
    end = text.index("\n}\n\nfn render", begin)
    arrays.write_text(text[:begin] + "    let execute = || {\n" + text[begin:end]
                      + "\n    };\n" + LOOP + text[end:])
    runtime = root / "package"
    runtime.mkdir()
    spec = root / "requirement.json"
    spec.write_bytes(sp.check_output(["target/release/examples/native-runtime-distribution",
                                      runtime, src / "package_core_v1.c"]))
    return ["--runtime-dir", runtime, "--runtime-requirement", spec]


def inputs():
    for n in [3, 65536]:
        yield str(n), [i % 31 - 15 for i in range(n)]
    rng = Random(19871)
    yield "fresh", [rng.randrange(-1000, 1001) for _ in range(4093)]
    yield "early", [2**63-1] + [0]*65535
    yield "late", [0]*65535 + [2**63-1]


def run(root):
    flags = package(root)
    timer = root / "measure"
    sp.run(["cc", "-O2", "performance/backends/measure.c", "-o", timer], check=True)
    cli = Path("target/release/tessera").resolve()
    os.sched_setaffinity(0, {6})
    env = dict(os.environ, TESSERA_NATIVE_REUSE="0", TESSERA_NATIVE_REUSE_STATS="0")
    for name, code in CHAINS.items():
        source = root / f"{name}.tes"
        source.write_text(code)
        builds = [(b, p) for b in BACKENDS for p in ("ordered", "fusion")]
        data = root / "input"
        data.write_text("1 2 3 2\n" if name == "scale" else "1 2 3\n")
        expected = sp.check_output([cli, "run", source, data])
        artifacts = {}
        for i in range(12):
            j = i % len(builds)
            for b, policy in builds[j:] + builds[:j]:
                exe = root / f"{name}-{b}-{policy}-{i}"
                cmd = [timer, cli, "build", source, "--backend", b, *flags, "--build-timings",
                       "-o", exe, *(["--native-fusion"] if policy == "fusion" else [])]
                p = sp.run(cmd, env=env, capture_output=True, text=True)
                if p.returncode:
                    raise RuntimeError(p.stderr)
                log, usage = p.stderr.rsplit("\nMEASURE ", 1)
                wall, rss = map(int, usage.split())
                child = sp.run([exe, data], capture_output=True, env=env, check=True)
                if child.stdout != expected or not child.stderr.startswith(b"RESIDENT "):
                    raise ValueError(child)
                artifacts[b, policy] = exe
                print(json.dumps(dict(chain=name, case="build", backend=b, policy=policy,
                                      sample=i, ns=wall, rss=rss, size=exe.stat().st_size,
                                      stages=json.loads(log)["stages_ns"])), flush=True)
        modes = [(b, p) for b in BACKENDS for p in ("ordered", "reuse", "fusion")]
        for b, policy in modes:
            exe = artifacts[b, "ordered" if policy == "reuse" else policy]
            probe = sp.run([exe, data], capture_output=True, check=True,
                           env=dict(env, TESSERA_NATIVE_REUSE_STATS="1",
                                    TESSERA_NATIVE_REUSE=str(int(policy == "reuse"))))
            recycled = int(policy == "reuse" and name == "adds")
            alloc = 0 if policy == "fusion" else (3 if name == "adds" else 2)-recycled
            if probe.stdout != expected or f"allocations={alloc} reuses={recycled} ".encode() not in probe.stderr:
                raise ValueError(probe)
        for tag, xs in inputs():
            data.write_text(" ".join(map(str, xs)) + (" 2\n" if name == "scale" else "\n"))
            oracle = sp.run([cli, "run", source, data], capture_output=True)
            if tag in ("early", "late"):
                assert oracle.returncode == 1 and b"overflow" in oracle.stderr
            else:
                answer = 2*(sum(xs)+2*len(xs)) if name == "scale" else 4*sum(xs)
                assert not oracle.returncode and oracle.stdout.decode().strip() == f"⟨result: {answer}⟩"
            for i in range(12):
                j = i % len(modes)
                for b, policy in modes[j:] + modes[:j]:
                    exe = artifacts[b, "ordered" if policy == "reuse" else policy]
                    child = sp.run([timer, exe, data], capture_output=True, timeout=15,
                                   env=dict(env, TESSERA_NATIVE_REUSE=str(int(policy == "reuse"))))
                    log, usage = child.stderr.rsplit(b"\nMEASURE ", 1)
                    first, err = log.split(b"\n", 1)
                    marker, elapsed, count = first.split()
                    if marker != b"RESIDENT" or (child.returncode, child.stdout, err) != (
                            oracle.returncode, oracle.stdout, oracle.stderr):
                        raise ValueError((child, oracle))
                    print(json.dumps(dict(chain=name, case=tag, backend=b, policy=policy,
                                          sample=i, ns=int(elapsed)/int(count), count=int(count),
                                          rss=int(usage.split()[1]))), flush=True)


def summarize(path):
    groups = {}
    for line in Path(path).read_text().splitlines():
        r = json.loads(line)
        key = tuple(r[k] for k in ("chain", "case", "backend", "policy"))
        rows = groups.setdefault(key, {})
        if r["sample"] in rows:
            raise ValueError(key)
        rows[r["sample"]] = r
    print("chain case backend policy median_us p95_us MAD_pct peak_KiB ratio wins lower_us emit_us")
    for name in CHAINS:
        for tag in ["build", *(tag for tag, _ in inputs())]:
            for b in BACKENDS:
                for policy in ("ordered", "fusion", "reuse"):
                    if tag == "build" and policy == "reuse":
                        continue
                    rows = groups.pop((name, tag, b, policy))
                    if set(rows) != set(range(12)):
                        raise ValueError("incomplete samples")
                    measured = [rows[i] for i in range(1, 12)]
                    times = [r["ns"]/1000 for r in measured]
                    if policy == "ordered":
                        baseline = times
                    med = median(times)
                    print(name, tag, b, policy, f"{med:.3f}", f"{max(times):.3f}",
                          f"{100*median(abs(t-med) for t in times)/med:.2f}",
                          max(r["rss"] for r in measured), f"{med/median(baseline):.3f}",
                          sum(x < y for x, y in zip(times, baseline)),
                          *(f"{median(r['stages'][s] for r in measured)/1000:.2f}"
                            if tag == "build" else "-" for s in ("lower_verify", "object_emit")))
    if groups:
        raise ValueError("unexpected samples")


if __name__ == "__main__":
    if len(sys.argv) == 2:
        summarize(sys.argv[1])
    else:
        with tempfile.TemporaryDirectory(dir="target") as tmp:
            run(Path(tmp).resolve())

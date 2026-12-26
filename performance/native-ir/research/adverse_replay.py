"""Check ordered outcomes before admitting an optimization experiment."""
import ctypes as ct
import hashlib
import json
import os
from pathlib import Path
import subprocess as sp
import sys
import tempfile

from adverse import cases, MIN, MAX

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from check import SOURCES, payload


def oracle(row):
    xs = row["input"]
    if row["program"] == "sum":
        total = 0
        for i, x in enumerate(xs):
            total += x
            if not MIN <= total <= MAX:
                return "sum overflow", i, None
        return None, None, total
    m, k, n = (row["dims"][axis] for axis in "mkn")
    # Stock renders any zero-cell result as [], including shape [3, 0].
    if m*n == 0:
        return None, None, []
    out = []
    for i in range(m):
        line = []
        for j in range(n):
            total = 0
            for d in range(k):
                product = xs[i*k+d] * xs[m*k+d*n+j]
                if not MIN <= product <= MAX:
                    return "matmul product overflow", i*n+j, None
                total += product
                if not MIN <= total <= MAX:
                    return "matmul sum overflow", i*n+j, None
            line.append(total)
        out.append(line)
    return None, None, out


def invoke(cmd, row):
    dims = ",".join(f"{a}={n}" for a, n in row["dims"].items())
    p = sp.run([*cmd, "--dims", dims, "--json"], input=payload(row["input"]),
               capture_output=True, timeout=30)
    if p.returncode == 1 and not p.stdout:
        return dict(error=json.loads(p.stderr.decode().replace(str(Path.cwd()) + "/", "$ROOT/")))
    if p.returncode or p.stderr:
        raise RuntimeError((cmd, p.returncode, p.stderr))
    out = p.stdout.decode().strip()
    if not out.startswith("⟨result: ") or not out.endswith("⟩"):
        raise ValueError(out[:120])
    return dict(value=json.loads(out[9:-1]), stdout=hashlib.sha256(p.stdout).hexdigest())


def private_entry(obj):
    # These two single-kernel fixtures use the flattened private v1 ABI.
    lib = obj.with_suffix(".so")
    shim = b"""#include <stdint.h>
extern uint32_t tessera_fn_0(const uint64_t *, uint64_t *, uint64_t *);
uint32_t run_kernel(const uint64_t *a, uint64_t *r, uint64_t *f) {
    return tessera_fn_0(a,r,f);
}
"""
    sp.run(["cc", "-shared", "-fPIC", "-Wl,--no-undefined", obj, "-x", "c", "-", "-o", lib],
           input=shim, check=True)
    fn = ct.CDLL(str(lib)).run_kernel
    fn.restype = ct.c_uint32
    fn.argtypes = [ct.POINTER(ct.c_uint64)] * 3
    return fn


def check_private(fn, row, reason, lane, expected):
    xs = row["input"]
    data = (ct.c_int64 * len(xs))(*xs)
    ptr = ct.addressof(data)
    if row["program"] == "sum":
        args = [ptr, len(xs)]
        output = (ct.c_uint64 * 1)()
        values = [expected]
    else:
        m, k, n = (row["dims"][axis] for axis in "mkn")
        output = (ct.c_uint64 * (m*n))()
        args = [ptr, m*k, ptr + 8*m*k, k*n, ct.addressof(output), m*n, 1, m, k, n]
        values = [v for line in (expected or []) for v in line]
    failure = (ct.c_uint64 * 3)()
    status = fn((ct.c_uint64 * len(args))(*args), output, failure)
    if reason:
        if status != 1 or list(failure)[1:] != [1, lane]:
            raise ValueError((row["case"], status, list(failure), lane))
        return list(failure)
    if status or [ct.c_int64(x).value for x in output] != values:
        raise ValueError((row["case"], status, list(failure)))
    return None


def run(root):
    release = Path("target/release").resolve()
    cli = Path(os.environ.get("TESSERA", release / "tessera"))
    if package := os.environ.get("PACKAGE"):
        runtime, spec = Path(package) / "runtime", Path(package) / "requirement.json"
    else:
        runtime = root / "runtime"
        runtime.mkdir()
        spec = root / "requirement.json"
        spec.write_bytes(sp.check_output([release / "examples/native-runtime-distribution",
                                         runtime, "runtime/native_cpu/package_core_v1.c"]))
    wrapper = root / "cc"
    wrapper.write_text('#!/bin/sh\nset -e\nfor x do case "$x" in */kernel.o) cp "$x" "$COPY_OBJECT";; esac\ndone\nexec /usr/bin/cc "$@"\n')
    wrapper.chmod(0o755)
    for program in ("sum", "matmul"):
        source = SOURCES[program]
        commands = {"interpreter": [cli, "run", source]}
        kernels = {}
        for mode in ("rust", "cranelift", "llvm"):
            dst = root / f"{program}-{mode}"
            # Only the system linker calls the wrapper, which keeps the kernel.
            flags = [] if mode == "rust" else ["--linker", "system", "--runtime-dir", runtime, "--runtime-requirement", spec]
            obj = dst.with_suffix(".o")
            env = dict(os.environ, PATH=f"{root}:{os.environ['PATH']}", COPY_OBJECT=str(obj))
            sp.run([cli, "build", source, "--backend", mode, "-o", dst, *flags],
                   env=env if flags else None, check=True, stdout=sp.DEVNULL)
            if flags:
                kernels[mode] = private_entry(obj)
            commands[mode] = [dst]
        for row in cases():
            if row["program"] != program:
                continue
            reason, lane, expected = oracle(row)
            replies = {name: invoke(cmd, row) for name, cmd in commands.items()}
            mismatches = []
            for name, reply in replies.items():
                if reason is None:
                    if reply.get("value") != expected:
                        mismatches.append(name)
                else:
                    error = reply.get("error", {})
                    if error.get("class") != "arithmetic" or reason not in error.get("message", ""):
                        mismatches.append(name)
                    elif program == "sum" and not error["message"].endswith(f"logical index {lane}"):
                        mismatches.append(name)
            differences = [name for name, reply in replies.items() if reply != replies["interpreter"]]
            records = {mode: check_private(fn, row, reason, lane, expected)
                       for mode, fn in kernels.items()}
            if records["llvm"] != records["cranelift"]:
                raise ValueError(records)
            for reply in replies.values():
                reply.pop("value", None)
            row.pop("input")
            print(json.dumps(dict(row, reason=reason, oracle_lane=lane, replies=replies, private=records,
                                  oracle_mismatch=mismatches, differences=differences)), flush=True)


def summarize(path):
    rows = list(map(json.loads, Path(path).read_text().splitlines()))
    keys = [(r["program"], r["case"], r["dims"]) for r in rows]
    if keys != [(r["program"], r["case"], r["dims"]) for r in cases()]:
        raise ValueError("unexpected or incomplete grid")
    print("program rows failures interpreter_miss rust_miss clif_miss llvm_miss rust_diff clif_diff llvm_diff private_lane_matches")
    for program in ("sum", "matmul"):
        group = [r for r in rows if r["program"] == program]
        matches = 0
        sites = {}
        for r in group:
            a, b = r["private"]["cranelift"], r["private"]["llvm"]
            if a != b:
                raise ValueError(r)
            if r["reason"]:
                if a[1:] != [1, r["oracle_lane"]] or sites.setdefault(r["reason"], a[0]) != a[0]:
                    raise ValueError(r)
                matches += 1
            elif a is not None:
                raise ValueError(r)
        if len(set(sites.values())) != len(sites):
            raise ValueError(sites)
        print(program, len(group), sum(bool(r["reason"]) for r in group),
              *(sum(name in r[field] for r in group)
                for field in ("oracle_mismatch", "differences")
                for name in ("interpreter", "rust", "cranelift", "llvm")
                if field != "differences" or name != "interpreter"), matches)


if __name__ == "__main__":
    if len(sys.argv) == 2:
        summarize(sys.argv[1])
    else:
        with tempfile.TemporaryDirectory(dir="target") as tmp:
            run(Path(tmp).resolve())

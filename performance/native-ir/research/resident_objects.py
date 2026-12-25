"""Collect release CLI objects and stock generated Rust for resident experiments."""
import os
from pathlib import Path
import subprocess as sp
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from check import SOURCES, TESS


def collect(root, program):
    runtime = root / "runtime"
    runtime.mkdir()
    spec = root / "requirement.json"
    spec.write_bytes(sp.check_output([TESS.parent / "examples/native-runtime-distribution",
                                     runtime, "runtime/native_cpu/package_core_v1.c"]))
    wrapper = root / "cc"
    wrapper.write_text('#!/bin/sh\nset -e\nfor x do case "$x" in */kernel.o) cp "$x" "$COPY_OBJECT";; esac\ndone\nexec /usr/bin/cc "$@"\n')
    wrapper.chmod(0o755)
    rustc = sp.check_output(["rustup", "which", "rustc"], text=True).strip()
    rs = root / "stock.rs"
    env = dict(os.environ, PATH=f"{HERE}/capture:"+os.environ["PATH"],
               REAL_RUSTC=rustc, CAPTURE_RS=str(rs))
    cmd = [TESS, "build", SOURCES[program]]
    sp.run([*cmd, "--backend", "rust", "-o", root / "stock"], check=True, env=env, stdout=sp.DEVNULL)
    for mode in ("cranelift", "llvm"):
        obj = root / f"{mode}.o"
        env = dict(os.environ, PATH=f"{root}:{os.environ['PATH']}", COPY_OBJECT=str(obj))
        sp.run([*cmd, "--backend", mode, "--runtime-dir", runtime, "--runtime-requirement", spec,
                "-o", root / mode], env=env, check=True, stdout=sp.DEVNULL)
        sp.run(["objcopy", "--redefine-sym", f"tessera_fn_0={mode}_entry", obj], check=True)
    return rs


if __name__ == "__main__":
    root = Path(sys.argv[1]).resolve()
    root.mkdir()
    collect(root, sys.argv[2])

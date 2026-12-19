"""Build a disposable Cargo binary with access to Tessera's private typed graph."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

here = Path(__file__).resolve().parent
root = here.parent
out = root / "target/performance"
out.mkdir(parents=True, exist_ok=True)
shutil.copyfile(root / "Cargo.lock", out / "Cargo.lock")
(out / "Cargo.toml").write_text((root / "Cargo.toml").read_text() + f"""
[[bin]]
name = "trial"
path = "{here}/trial.rs"
[[bin]]
name = "emit"
path = "{here}/emit.rs"
""")
os.environ["RUSTFLAGS"] = "-C target-cpu=native"
os.environ["CARGO_TARGET_DIR"] = str(out / "build")
exe = out / "build/release/trial"
generated = out / "generated.rs"
os.environ["KERNELS"] = str(generated)
os.environ.setdefault("TESSERA_LIB", str(root / "src/lib.rs"))


def build(name):
    start = time.monotonic()
    subprocess.run(["cargo", "build", "--quiet", "--locked", "--release", "--bin", name], cwd=out, check=True)
    print(f"{name} build {time.monotonic()-start:.3f}s", file=sys.stderr)


build("emit")
code = subprocess.check_output([exe.with_name("emit")])
if not generated.exists() or code != generated.read_bytes():
    generated.write_bytes(code)
for name in ("analyze", "held"):
    report = out / f"{name}.rs"
    code = subprocess.check_output([exe.with_name("emit"), name])
    if not report.exists() or code != report.read_bytes():
        report.write_bytes(code)
build("trial")
os.execv(exe, [str(exe), *sys.argv[1:]])

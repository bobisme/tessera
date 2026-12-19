"""Run from repository root after cargo build. No Python dependencies."""
from pathlib import Path
import re
import subprocess
import tempfile
import time


def run(*args, data=None):
    return subprocess.run(args, input=data, capture_output=True, text=True, check=True)


def measure(exe, data, dims=""):
    warm = run(exe, "--bench", "--dims", dims, data=data)
    start = time.perf_counter()
    cold = run(exe, "--dims", dims, data=data)
    elapsed = (time.perf_counter() - start) * 1e3
    assert warm.stdout == cold.stdout
    times = re.search(r"resident_us=(\S+) transfer_inclusive_us=(\S+)", warm.stderr)
    return cold.stdout.strip(), *times.groups(), f"{elapsed:.3f}"


with tempfile.TemporaryDirectory() as work:
    d = Path(work)
    cli = "target/debug/tessera"
    (d / "energy.rs").write_text(run(cli, "plan", "examples/energy.tes", "--rust").stdout)
    (d / "cpu.rs").write_text(Path("performance/gpu/cpu.rs").read_text())
    run("rustc", "--edition=2024", "-O", "-Ctarget-cpu=native", d / "cpu.rs", "-o", d / "cpu")
    for target in ("cuda", "cuda-tree"):
        run(cli, "build", "examples/energy.tes", "--target", target, "-o", d / target)
    print("n\trust_us\tcpu_us\tstrict_us\ttree_us\ttree_with_copy_us\ttree_process_ms")
    for n in (256, 4096, 16384, 65536, 262144, 1048576, 4194304):
        data = "1 -1 " * (n // 2)
        cpu = run(d / "cpu", str(n)).stdout.strip()
        answer, tree, copy, process = measure(d / "cuda-tree", data)
        assert answer == f"⟨result: {n}⟩"
        strict = "-"
        if n <= 65536:
            ordered, strict, _, _ = measure(d / "cuda", data)
            assert ordered == answer
        print(n, cpu, strict, tree, copy, process, sep="\t", flush=True)
    print("side\tcuda_us\tcuda_with_copy_us\tcublas_us\tcublas_with_copy_us")
    for target in ("cuda", "cublas"):
        run(cli, "build", "examples/gpu-product.tes", "--target", target, "-o", d / ("mm-"+target))
    for n in (32, 128, 512):
        data = "1 " * (2 * n * n)
        dims = f"m={n},n={n}"
        a, t1, c1, _ = measure(d / "mm-cuda", data, dims)
        b, t2, c2, _ = measure(d / "mm-cublas", data, dims)
        assert a == b and re.findall(r"\d+", a) == [str(n)] * (n*n)
        print(n,t1,c1,t2,c2,sep="\t",flush=True)

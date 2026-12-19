"""Run with python3 performance/gpu/session.py after cargo build."""
from pathlib import Path
import statistics
import subprocess
import tempfile
import time


def timed(f):
    start = time.perf_counter_ns()
    result = f()
    return result, (time.perf_counter_ns() - start) / 1000


def measure(exe, rows, cols):
    args = [exe, "--dims", f"rows={rows},cols={cols}"]
    values = "1 " * (rows * cols) + "0 " * cols + "2 " * (rows * cols)
    # Every column fits the same scale; the residual halves per step.
    rate = 0.25 / rows
    expected = "⟨result: [" + ", ".join([str(-4 * rows)] * cols) + "]⟩"

    def fresh():
        output = subprocess.check_output(args, input=values, text=True)
        assert output.strip() == expected

    cold = statistics.median(timed(fresh)[1] for _ in range(3))
    with subprocess.Popen(args + ["--session"], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, text=True) as child:
        def send(line):
            child.stdin.write(line + "\n")
            child.stdin.flush()
            answer = child.stdout.readline().strip()
            if not answer or answer.startswith("error:"):
                raise RuntimeError(answer)
            return answer

        assert send("load " + values) == "ready"
        assert send("run") == expected
        initial = rows * cols * 4
        reset = "set 1 " + "0 " * cols

        def sample(count):
            samples = []
            for _ in range(9):
                assert send(reset) == "ok"
                assert float(send("loss")) == initial
                answer, elapsed = timed(lambda: send(f"step {count} {rate}"))
                assert answer == f"ok {count}"
                assert float(send("loss")) == initial * 0.25**count
                samples.append(elapsed / count)
            return statistics.median(samples)

        one = sample(1)
        batch = sample(16)
        assert send("quit") == "bye"
    print(f"{rows}x{cols}\t{cold/1000:.3f}\t{one:.3f}\t{batch:.3f}", flush=True)


with tempfile.TemporaryDirectory() as work:
    exe = Path(work) / "fit"
    subprocess.run(["target/debug/tessera", "build", "examples/gpu-fit.tes",
                    "--target", "cuda-tree", "-o", exe], check=True,
                   stdout=subprocess.DEVNULL)
    print("rows_x_cols\tfresh_grad_ms\twarm_step_us\tbatch_us_per_step")
    for rows, cols in [(2, 2), (64, 256), (256, 1024), (1024, 1024)]:
        measure(exe, rows, cols)

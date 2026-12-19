"""Check the XOR fit and measure warm resident SGD. Run after cargo build."""
from pathlib import Path
import statistics
import subprocess
import tempfile
import time


def measure(exe, target):
    data = Path("examples/gpu-xor.input").read_text().split()
    with subprocess.Popen([exe, "--dims", "n=4,d=3,h=3,k=1", "--session"],
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as child:
        def send(command):
            child.stdin.write(command + "\n")
            child.stdin.flush()
            response = child.stdout.readline().strip()
            if not response or response.startswith("error:"):
                raise RuntimeError(response)
            return response

        send("load " + " ".join(data))
        samples = []
        for trial in range(10):
            send("set 1 " + " ".join(data[12:21]))
            send("set 2 " + " ".join(data[21:24]))
            initial = float(send("loss"))
            start = time.perf_counter_ns()
            send("step 500 0.05")
            elapsed = time.perf_counter_ns() - start
            final = float(send("loss"))
            if not (2 < initial < 3 and 0 <= final < 2e-9):
                raise ValueError((initial, final))
            if trial:
                samples.append(elapsed / 500_000)
        send("quit")
    print(f"{target}\t{initial:.12g}\t{final:.12g}\t{statistics.median(samples):.3f}")


with tempfile.TemporaryDirectory() as work:
    print("target\tinitial_loss\tloss_500\tus_per_step")
    for target in ("cuda", "cuda-tree"):
        binary = Path(work) / target
        subprocess.run(["target/debug/tessera", "build", "examples/gpu-mlp.tes",
                        "--target", target, "-o", binary], check=True,
                       stdout=subprocess.DEVNULL)
        measure(binary, target)

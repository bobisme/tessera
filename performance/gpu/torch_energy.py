"""Optional comparison, run in an existing PyTorch CUDA environment."""
import statistics
import torch


def energy(x):
    return (x * x).sum()


def median(f, x):
    for _ in range(5):
        assert f(x).item() == len(x)
    times = []
    start = torch.cuda.Event(enable_timing=True)
    end = torch.cuda.Event(enable_timing=True)
    for _ in range(9):
        start.record()
        f(x)
        end.record()
        end.synchronize()
        times.append(start.elapsed_time(end)*1000)
    return statistics.median(times)


torch._dynamo.config.recompile_limit = 32
compiled = torch.compile(energy)
specialized = torch.compile(energy, dynamic=False)
print("n\teager_us\tcompiled_us\tstatic_us")
for n in (256, 4096, 16384, 65536, 262144, 1048576, 4194304):
    x = torch.tensor([1., -1.], device="cuda").repeat(n//2)
    print(n, f"{median(energy,x):.3f}", f"{median(compiled,x):.3f}",
          f"{median(specialized,x):.3f}", sep="\t", flush=True)

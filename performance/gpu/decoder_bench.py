"""Optional PyTorch comparison. Run from the repository root on an idle GPU."""
from collections import Counter
import json
from pathlib import Path
import re
import statistics
import subprocess
import sys
import time

import torch
from torch.nn import functional as nn

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "examples"))
from decoder import D, H, T, RATE, Decoder, corpus, initial, sample, shapes, window


def median_us(fn, iterations=16):
    values = []
    for trial in range(10):
        torch.cuda.synchronize()
        start = time.perf_counter_ns()
        for _ in range(iterations):
            fn()
        torch.cuda.synchronize()
        if trial:
            values.append((time.perf_counter_ns() - start) / 1000 / iterations)
    return statistics.median(values)


def profile(binary, dims, batch, params):
    values = batch[:-1] + batch[1:] + [x for p in params for x in p]
    result = subprocess.run([binary, "--bench", "--dims", dims], text=True,
                            input=" ".join(map(str, values)), capture_output=True, check=True)
    groups = Counter()
    for name, elapsed in re.findall(r"pass=(\w+) us=([\d.]+)", result.stderr):
        group = name.split("_")[0]
        groups[group] += float(elapsed)
    print(result.stderr.splitlines()[-1])
    print("Tessera instrumented passes (us)", {k: round(x, 3) for k,x in groups.items()})


def main(binary):
    torch.backends.cuda.matmul.allow_tf32 = False
    print(torch.__version__, torch.cuda.get_device_name())
    alphabet, train, _valid, _digest = corpus()
    v = len(alphabet)
    params = initial(v)
    batch = window(train, 0)
    model = Decoder(binary, alphabet)
    try:
        profile(binary, model.dims, batch, params)
        model.batch(batch)
        expected_loss = float(model.send("loss"))
        fields = re.sub(r"\w+:", "", model.send("run"))
        expected_grad = torch.tensor([float(x) for x in re.findall(
            r"-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?", fields)])
        expected_logits = torch.tensor(json.loads(model.send("logits")))
        prompt = "alice was "
        model.generate(prompt, 16, 0.8)
        speed = statistics.median(model.generate(prompt, 240, 0.8)[1] for _ in range(5))
        print(f"Tessera generation chars/s={speed:.1f}")
        model.batch(batch)
        model.send("loss")
        # Same tokens and starting weights, on device. One status reply per
        # command covering 16 updates, including the final gradient check.
        resident = median_us(lambda: model.send(f"adamw 16 {RATE}"), 1) / 16
        print(f"Tessera resident AdamW us={resident:.3f}")
        batches = [window(train, i) for i in range(160)]
        source = iter(batches)

        def change():
            model.batch(next(source))
            model.send(f"adamw 1 {RATE}")

        print(f"Tessera changing-window AdamW us={median_us(change):.3f}")
    finally:
        model.close()

    # Pack both heads into one projection, then use PyTorch's SDPA.
    ps = [torch.tensor(a, device="cuda").reshape(shape) for a, shape in zip(params, shapes(v))]
    emb, pos, *_, up, down, out = ps
    qkv = torch.cat([ps[j] for j in (2, 6, 3, 7, 4, 8)], dim=1)
    proj = torch.cat([ps[5], ps[9]], dim=0)
    weights = [emb, pos, qkv, proj, up, down, out]
    for p in weights:
        p.requires_grad_()
    x = torch.tensor(batch[:-1], device="cuda")
    labels = torch.tensor(batch[1:], device="cuda")

    def forward():
        inp = emb[x] + pos
        joined = nn.layer_norm(inp, (D,)) @ qkv
        q, k, val = joined.reshape(T, 3, 2, H).permute(1, 2, 0, 3).unbind()
        heads = nn.scaled_dot_product_attention(q[None], k[None], val[None], is_causal=True)
        hidden = inp + heads.squeeze(0).transpose(0, 1).reshape(T, D) @ proj
        z = nn.layer_norm(hidden, (D,)) @ up
        activation = z * 0.5 * (1 + z / (1 + z.square()).sqrt())
        return nn.layer_norm(hidden + activation @ down, (D,)) @ out

    opt = torch.optim.AdamW(weights, lr=RATE, fused=True, capturable=True)

    def backward():
        opt.zero_grad(set_to_none=True)
        logits = forward()
        loss = nn.cross_entropy(logits, labels, reduction="sum")
        loss.backward()
        return logits, loss

    logits, loss = backward()
    q1, q2, k1, k2, v1, v2 = qkv.grad.chunk(6, dim=1)
    o1, o2 = proj.grad.chunk(2, dim=0)
    grad = torch.cat([p.flatten() for p in (emb.grad, pos.grad, q1, k1, v1, o1,
                                            q2, k2, v2, o2, up.grad, down.grad, out.grad)]).cpu()
    scores = logits[-1].detach().cpu()
    print(f"abs errors loss={abs(loss.item()-expected_loss):.6g} "
          f"logits={(scores-expected_logits).abs().max():.6g} "
          f"grad={(grad-expected_grad).abs().max():.6g}")
    assert abs(loss.item()-expected_loss) < 0.001
    torch.testing.assert_close(scores, expected_logits, atol=5e-5, rtol=1e-4)
    torch.testing.assert_close(grad, expected_grad, atol=2e-4, rtol=1e-4)
    del logits, loss

    @torch.no_grad()
    def generation(capture):
        if capture:
            graph = torch.cuda.CUDAGraph()
            with torch.cuda.graph(graph, stream=torch.cuda.current_stream()):
                output = forward()

        def predict(inputs, row):
            x.copy_(torch.tensor(inputs, device="cuda"))
            if capture:
                graph.replay()
                return output[row].tolist()
            return forward()[row].tolist()

        sample(alphabet, predict, prompt, 16, 0.8)
        speed = statistics.median(sample(alphabet, predict, prompt, 240, 0.8)[1] for _ in range(5))
        print(f"PyTorch {'graph' if capture else 'eager'} generation chars/s={speed:.1f}")

    generation(False)
    generation(True)
    x.copy_(torch.tensor(batch[:-1], device="cuda"))

    def update():
        backward()
        opt.step()

    print(f"PyTorch eager forward+backward us={median_us(backward):.3f}")
    print(f"PyTorch eager resident AdamW us={median_us(update):.3f}")
    source = iter(batches)

    def change_torch():
        data = torch.tensor(next(source), device="cuda")
        x.copy_(data[:-1])
        labels.copy_(data[1:])
        update()
        torch.cuda.synchronize()

    print(f"PyTorch eager changing-window AdamW us={median_us(change_torch):.3f}")
    x.copy_(torch.tensor(batch[:-1], device="cuda"))
    labels.copy_(torch.tensor(batch[1:], device="cuda"))
    # A captured graph removes repeated Python submission overhead.
    stream = torch.cuda.current_stream()
    for _ in range(5):
        update()
    for name, fn in (("forward+backward", backward), ("resident AdamW", update)):
        graph = torch.cuda.CUDAGraph()
        with torch.cuda.graph(graph, stream=stream):
            fn()
        print(f"PyTorch CUDA graph {name} us={median_us(graph.replay):.3f}")
    assert all(torch.isfinite(p).all() for p in weights)


if __name__ == "__main__":
    with torch.cuda.stream(torch.cuda.Stream()):
        main(Path(sys.argv[1]).resolve())

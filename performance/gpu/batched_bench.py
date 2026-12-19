"""Compare every first-batch gradient and time warm, resident training."""
import json
from pathlib import Path
import re
import statistics
import sys
import time

import torch
from torch.nn import functional as nn

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "examples"))
from batched import B, T, D, H, Batched, batch, corpus, initial, shapes


def reference(v, windows):
    torch.backends.cuda.matmul.allow_tf32 = False
    params = [torch.tensor(data, device="cuda").reshape(shape).requires_grad_()
              for data, shape in zip(initial(v), shapes(v))]
    ids = torch.tensor(windows, device="cuda")
    hidden = params[0][ids[:, :-1]] + params[1]
    weights = iter(params[2:])
    for _ in range(2):
        norm = nn.layer_norm(hidden, (D,))
        heads = []
        for _ in range(4):
            q, k, value = [norm @ next(weights) for _ in range(3)]
            heads.append(nn.scaled_dot_product_attention(q, k, value, is_causal=True)
                         @ next(weights))
        hidden = hidden + sum(heads)
        z = nn.layer_norm(hidden, (D,)) @ next(weights)
        activation = z * 0.5 * (1 + z / (1 + z.square()).sqrt())
        hidden = hidden + activation @ next(weights)
    scores = nn.layer_norm(hidden, (D,)) @ next(weights)
    loss = nn.cross_entropy(scores.reshape(-1, v), ids[:, 1:].reshape(-1), reduction="sum")
    loss.backward()
    grads = torch.cat([w.grad.flatten() for w in params]).cpu()
    return loss.item(), scores.detach().cpu(), grads


def main(binary):
    alphabet, train, _ = corpus()
    windows = batch(train, 0)
    print(torch.__version__, torch.cuda.get_device_name())
    loss, scores, grads = reference(len(alphabet), windows)
    print("reference loss", loss, "parameters", grads.numel())
    for tf32 in (False, True):
        for fuse in (False, True):
            model = Batched(binary, alphabet, tf32, fuse)
            try:
                model.batch(windows)
                value = float(model.send("loss"))
                actual = torch.tensor([json.loads(model.send(f"logits {i}"))
                                       for i in range(B*T)]).reshape_as(scores)
                fields = re.sub(r"\w+:", "", model.send("run"))
                grad = torch.tensor([float(x) for x in re.findall(
                    r"-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?", fields)])
                relative = ((grad-grads).norm()/grads.norm()).item()
                print(f"tf32={tf32} fuse={fuse} loss={value} "
                      f"logit_max={(actual-scores).abs().max():.6g} "
                      f"grad_max={(grad-grads).abs().max():.6g} grad_rel_l2={relative:.6g}")
                assert relative < (0.01 if tf32 else 0.0001)
                assert abs(value-loss) < (1 if tf32 else 0.005)
                assert (actual-scores).abs().max() < (0.05 if tf32 else 0.0001)
                if fuse:
                    assert value == plain_loss
                    assert torch.equal(actual, plain_scores) and torch.equal(grad, plain_grad)
                else:
                    plain_loss, plain_scores, plain_grad = value, actual, grad
                times = []
                for _ in range(10):
                    start = time.perf_counter_ns()
                    model.send("adamw 16 0.0004")
                    times.append((time.perf_counter_ns()-start)/16000)
                print(f"resident_us={statistics.median(times[1:]):.2f}")
            finally:
                model.close()


if __name__ == "__main__":
    main(sys.argv[1])

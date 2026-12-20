"""Four independent character sequences, one shared AdamW update."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import random
import subprocess
import time
import urllib.request

from decoder import Decoder, sample

B, T, D, H, F = 4, 64, 256, 32, 768
N = B * T
URL = "https://raw.githubusercontent.com/karpathy/char-rnn/master/data/tinyshakespeare/input.txt"
DIGEST = "86c4e6aa9db7c042ec79f339dcb96d42b0075e16b8fc2e86bf0ca57e2dc565ed"


def corpus():
    path = Path("target/tinyshakespeare.txt")
    if path.exists():
        data = path.read_bytes()
    else:
        with urllib.request.urlopen(URL, timeout=30) as response:
            data = response.read()
    if hashlib.sha256(data).hexdigest() != DIGEST:
        raise ValueError("unexpected Tiny Shakespeare edition")
    if not path.exists():
        path.parent.mkdir(exist_ok=True)
        path.write_bytes(data)
    text = data.decode("utf-8")
    split = len(text) * 9 // 10
    alphabet = sorted(set(text[:split]))
    ids = {c: i for i, c in enumerate(alphabet)}
    tokens = [ids[c] for c in text]
    return alphabet, tokens[:split], tokens[split:]


def shapes(v):
    head = [(D, H)] * 3 + [(H, D)]
    block = head * 4 + [(D, F), (F, D)]
    return [(v, D), (T, D)] + block * 2 + [(D, v)]


def initial(v):
    rng = random.Random(73)
    return [[rng.gauss(0, 0.02 if i == 1 else 0.032) for _ in range(m*n)]
            for i, (m, n) in enumerate(shapes(v))]


def batch(train, step):
    rng = random.Random(9001 + step)
    offsets = [rng.randrange(len(train)-T) for _ in range(B)]
    return windows_from_offsets(train, offsets)


def windows_from_offsets(train, offsets):
    validate_offsets(len(train), offsets)
    return [train[i:i+T+1] for i in offsets]


def validate_offsets(train_len, offsets):
    if not isinstance(offsets, list) or len(offsets) != B or any(
        type(offset) is not int or not 0 <= offset < train_len - T for offset in offsets
    ):
        raise ValueError(f"expected {B} integer offsets for complete {T+1}-token windows")


def read_batch_offsets(path, train_len, start, steps):
    """Read the explicit offsets in a `tessera random window-next` response."""
    state = json.loads(path.read_text())
    cursor = state["cursor"]
    sampler = cursor["sampler"]
    if (sampler.get("version") != "windows/1"
            or sampler["key"].get("generator") != "philox4x32-10/1"):
        raise ValueError("unsupported batch sampler or generator version")
    if (state["rows"] != list(range(B)) or sampler["corpus_len"] != train_len
            or sampler["window_len"] != T + 1):
        raise ValueError("explicit batch layout differs from training layout")
    offsets = state["offsets"]
    end = cursor["next_step"]
    if type(end) is not int or not 0 <= end <= 2**63 or not isinstance(offsets, list):
        raise ValueError("invalid batch cursor or offsets")
    first = end - len(offsets)
    if not 0 <= first <= start <= start + steps <= end:
        raise ValueError("explicit batches do not cover the requested absolute steps")
    selected = offsets[start-first:start-first+steps]
    # Reject an invalid later step before the first update changes model state.
    for batch_offsets in selected:
        validate_offsets(train_len, batch_offsets)
    return selected


class Batched(Decoder):
    def __init__(self, binary, alphabet, tf32=False, fuse=True):
        self.alphabet = alphabet
        self.dims = f"t={N},v={len(alphabet)},d={D},f={F}"
        params = initial(len(alphabet))
        self.proc = subprocess.Popen(
            [Path(binary).resolve(), "--session", "--dims", self.dims],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
            env=dict(os.environ, TESSERA_GPU_TF32=str(int(tf32)), TESSERA_GPU_FUSE=str(int(fuse))))
        self.send("load " + "0 " * (2*N) + " ".join(map(str, list(range(T))*B))
                  + " " + " ".join(str(x) for p in params for x in p))

    def batch(self, windows):
        self.send("set 0 " + " ".join(str(x) for w in windows for x in w[:-1]))
        self.send("set 1 " + " ".join(str(x) for w in windows for x in w[1:]))

    def validate(self, valid):
        total = 0.
        count = (len(valid)-1) // N
        for i in range(0, count*N, N):
            self.batch([valid[j:j+T+1] for j in range(i, i+N, T)])
            total += float(self.send("loss"))
        return total / (N*count)

    def generate(self, prompt, count, temperature):
        def predict(inputs, row):
            self.send("set 0 " + " ".join(map(str, inputs)) + " 0" * (N-T))
            return json.loads(self.send(f"logits {row}"))
        return sample(self.alphabet, predict, prompt, count, temperature, context=T)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("binary")
    parser.add_argument("--tf32", action="store_true")
    parser.add_argument("--steps", type=int, default=5000)
    parser.add_argument("--resume", type=Path)
    parser.add_argument("--save", type=Path)
    parser.add_argument("--batch-offsets", type=Path,
                        help="use explicit training batches from tessera random window-next")
    parser.add_argument("--prompt", default="ROMEO:\n")
    args = parser.parse_args()
    alphabet, train, valid = corpus()
    if args.steps < 0 or not args.prompt or set(args.prompt)-set(alphabet):
        parser.error("expected nonnegative steps and a prompt in the corpus alphabet")
    print("parameters", sum(m*n for m, n in shapes(len(alphabet))), "vocab", len(alphabet),
          "train", len(train), "validation", len(valid), "tf32", args.tf32)
    model = Batched(args.binary, alphabet, args.tf32)
    try:
        start = 0
        if args.resume:
            state = json.loads(args.resume.read_text())
            if state["tf32"] != args.tf32 or state["corpus"] != DIGEST:
                raise ValueError("checkpoint precision or corpus mismatch")
            model.send("restore " + state["snapshot"])
            start = int(state["snapshot"].split()[1])
        explicit = (read_batch_offsets(args.batch_offsets, len(train), start, args.steps)
                    if args.batch_offsets else None)
        elapsed = 0.
        for step in range(start, start + args.steps + 1):
            if step in (start, start + args.steps) or step % 1000 == 0:
                loss = model.validate(valid)
                print(f"step={step} nats={loss:.5f} perplexity={math.exp(loss):.4f}", flush=True)
            if step == start + args.steps:
                break
            now = time.perf_counter()
            windows = (batch(train, step) if explicit is None
                       else windows_from_offsets(train, explicit[step-start]))
            model.batch(windows)
            model.send("adamw 1 0.0004")
            elapsed += time.perf_counter() - now
        if elapsed:
            print(f"training_chars_s={N*args.steps/elapsed:.1f}")
        if args.save:
            args.save.write_text(json.dumps(dict(corpus=DIGEST, tf32=args.tf32,
                                                snapshot=model.send("snapshot"))) + "\n")
        text, speed = model.generate(args.prompt, 300, 0.8)
        print(f"generation_chars_s={speed:.1f}\n{text}")
    finally:
        model.close()


if __name__ == "__main__":
    main()

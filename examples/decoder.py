"""Train examples/decoder.tes on a local text or the pinned Alice edition."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import random
import statistics
import subprocess
import time
import urllib.request


ALICE = "https://www.gutenberg.org/cache/epub/11/pg11.txt"
SOURCE_HASH = "01b38ea4c710a84bc18d0bd41271a5a1a92b94e97b2812f4dece97d4a694725e"
T, D, H, F = 96, 32, 16, 64
RATE = 0.002


def corpus(path=None):
    if path is None:
        cached = Path("target/alice-pg11.txt")
        if not cached.exists():
            with urllib.request.urlopen(ALICE, timeout=30) as response:
                data = response.read()
            if hashlib.sha256(data).hexdigest() != SOURCE_HASH:
                raise ValueError("Alice edition changed; use --text for an unpinned corpus")
            cached.parent.mkdir(exist_ok=True)
            cached.write_bytes(data)
        if hashlib.sha256(cached.read_bytes()).hexdigest() != SOURCE_HASH:
            raise ValueError("Alice file differs from pinned edition")
        text = cached.read_text(encoding="utf-8")
        text = text[text.index("\nCHAPTER I.\n"):text.index("\nTHE END")]
        text = text.translate(str.maketrans({"“": '"', "”": '"', "’": "'", "‘": "'",
                                            "—": "-", "_": ""}))
    else:
        text = path.read_text(encoding="utf-8")
    text = " ".join(text.lower().split())
    split = text.index("chapter xii.") if path is None else len(text) * 9 // 10
    if min(split, len(text) - split) <= T:
        raise ValueError("both splits need at least 97 normalized characters")
    alphabet = sorted(set(text[:split]))
    if " " not in alphabet:
        raise ValueError("training text needs spaces")
    # Reserve a symbol for unseen validation characters when necessary.
    if set(text[split:]) - set(alphabet) and "�" not in alphabet:
        alphabet.append("�")
    lookup = {c: i for i, c in enumerate(alphabet)}
    encoded = [lookup.get(c, lookup.get("�")) for c in text]
    return alphabet, encoded[:split], encoded[split:], hashlib.sha256(text.encode()).hexdigest()


def shapes(v, stacked=False):
    d, f, heads, depth = (128, 384, 4, 2) if stacked else (D, F, 2, 1)
    head = [(d, H)] * 3 + [(H, d)]
    block = head * heads + [(d, f), (f, d)]
    return [(v, d), (T, d)] + block * depth + [(d, v)]


def initial(v, stacked=False):
    rng = random.Random(73)
    sigma = 0.045 if stacked else 0.10
    return [[rng.gauss(0, sigma if i != 1 else 0.02) for _ in range(m * n)]
            for i, (m, n) in enumerate(shapes(v, stacked))]


def window(train, step):
    start = random.Random(9001 + step).randrange(len(train) - T)
    return train[start:start + T + 1]


def sample(alphabet, predict, prompt, count, temperature, seed=91, context=T):
    rng = random.Random(seed)
    tokens = [alphabet.index(c) for c in prompt]
    if not tokens:
        raise ValueError("prompt must contain at least one character")
    start = time.perf_counter()
    for _ in range(count):
        prefix = tokens[-context:]
        logits = predict(prefix + [0] * (context - len(prefix)), len(prefix) - 1)
        peak = max(logits)
        weights = [math.exp((x - peak) / temperature) for x in logits]
        tokens.append(rng.choices(range(len(weights)), weights)[0])
    return "".join(alphabet[i] for i in tokens), count / (time.perf_counter() - start)


class Decoder:
    def __init__(self, binary, alphabet, stacked=False):
        self.alphabet = alphabet
        layout = shapes(len(alphabet), stacked)
        self.dims = f"t={T},d={layout[0][1]},v={len(alphabet)},f={layout[-2][0]}"
        self.proc = subprocess.Popen([Path(binary).resolve(), "--session", "--dims", self.dims],
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        params = initial(len(alphabet), stacked)
        self.send("load " + "0 " * (2 * T) + " ".join(str(x) for p in params for x in p))

    def send(self, line):
        if "\n" in line or "\r" in line:
            raise ValueError("expected one command")
        print(line, file=self.proc.stdin, flush=True)
        result = self.proc.stdout.readline().strip()
        if not result or result.startswith("error:"):
            raise RuntimeError(result or "session closed")
        return result

    def batch(self, tokens):
        self.send("set 0 " + " ".join(map(str, tokens[:-1])))
        self.send("set 1 " + " ".join(map(str, tokens[1:])))

    def validate(self, valid):
        losses = []
        for i in range(0, len(valid) - T, T):
            self.batch(valid[i:i+T+1])
            losses.append(float(self.send("loss")) / T)
        return statistics.mean(losses)

    def generate(self, prompt, count, temperature, seed=91, cache=True):
        cache = cache and os.environ.get("TESSERA_GPU_TF32") != "1"
        previous = None
        def predict(inputs, row):
            nonlocal previous
            incremental = cache and previous is not None and row == previous + 1
            previous = row
            if incremental:
                return json.loads(self.send(f"append {row} {inputs[row]}"))
            self.send("set 0 " + " ".join(map(str, inputs)))
            return json.loads(self.send(f"logits {row}"))
        return sample(self.alphabet, predict, prompt, count, temperature, seed)

    def close(self):
        if self.proc.poll() is None:
            self.send("quit")
        self.proc.wait()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    parser.add_argument("--stacked", action="store_true", help="use the stacked.tes architecture")
    parser.add_argument("--no-cache", action="store_true", help="recompute all positions for every character")
    parser.add_argument("--text", type=Path, help="local UTF-8 corpus; default downloads Alice once")
    parser.add_argument("--steps", type=int, default=10000)
    parser.add_argument("--resume", type=Path)
    parser.add_argument("--save", type=Path)
    parser.add_argument("--prompt", default="alice was ")
    parser.add_argument("--chars", type=int, default=240)
    parser.add_argument("--temperature", type=float, default=0.8)
    args = parser.parse_args()
    if args.steps < 0 or args.chars < 1 or not 0 < args.temperature < math.inf:
        parser.error("expected nonnegative steps, positive length and positive finite temperature")
    alphabet, train, valid, digest = corpus(args.text)
    if not args.prompt or set(args.prompt) - set(alphabet):
        parser.error("choose a nonempty prompt using characters from the normalized corpus")
    model = Decoder(args.binary, alphabet, args.stacked)
    rate = 0.0006 if args.stacked else RATE
    try:
        start = 0
        if args.resume:
            checkpoint = json.loads(args.resume.read_text())
            if checkpoint["corpus"] != digest or checkpoint["alphabet"] != alphabet:
                raise ValueError("checkpoint corpus or vocabulary mismatch")
            model.send("restore " + checkpoint["state"])
            start = int(checkpoint["state"].split()[1])
        print(model.dims, "parameters", sum(m*n for m, n in shapes(len(alphabet), args.stacked)),
              "train", len(train), "validation", len(valid))
        elapsed = 0.
        for step in range(start, start + args.steps + 1):
            if step in (start, start + args.steps) or step % 2000 == 0:
                loss = model.validate(valid)
                print(f"step={step} nats={loss:.5f} perplexity={math.exp(loss):.4f}", flush=True)
            if step == start + args.steps:
                break
            now = time.perf_counter()
            model.batch(window(train, step))
            model.send(f"adamw 1 {rate}")
            elapsed += time.perf_counter() - now
        if elapsed:
            print(f"training_chars_s={T*args.steps/elapsed:.1f}")
        if args.save:
            state = dict(corpus=digest, alphabet=alphabet, state=model.send("snapshot"))
            args.save.write_text(json.dumps(state) + "\n")
        sample, speed = model.generate(args.prompt, args.chars, args.temperature, cache=not args.no_cache)
        print(f"generation_chars_s={speed:.1f}\n{sample}")
    finally:
        model.close()


if __name__ == "__main__":
    main()

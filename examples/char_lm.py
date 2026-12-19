"""Train the Tessera character model on a reproducible miniature corpus."""
import argparse
import itertools
import json
import math
from pathlib import Path
import random
import subprocess


def corpus():
    colors = ["red", "tan", "big", "old"]
    animals = ["cat", "dog", "fox", "hen"]
    verbs = ["sat", "ran", "hid"]
    lines = [
        f"a {a} {b} {c} by a {d} {e}.\n"
        for a, b, c, d, e in itertools.product(colors, animals, verbs, colors, animals)
        if b != e
    ]
    random.Random(17).shuffle(lines)
    return lines[64:], lines[:64]


TRAIN, TEST = corpus()
ALPHABET = sorted(set("".join(TRAIN)))
T, V, D = len(TRAIN[0]) - 1, len(ALPHABET), 16
DIMS = f"t={T},v={V},d={D}"
PARAMS = V * D * 2 + T * D + 3 * D * D


def ids(text):
    return " ".join(str(ALPHABET.index(c)) for c in text)


class Model:
    def __init__(self, binary):
        self.proc = subprocess.Popen([binary, "--session", "--dims", DIMS],
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        rng = random.Random(23)
        params = " ".join(str(rng.gauss(0, 0.18)) for _ in range(PARAMS))
        self.send("load " + "0 " * (T * 2) + params)

    def send(self, command):
        print(command, file=self.proc.stdin, flush=True)
        result = self.proc.stdout.readline().strip()
        if not result or result.startswith("error:"):
            raise RuntimeError(result or "session closed")
        return result

    def batch(self, line):
        self.send("set 0 " + ids(line[:-1]))
        self.send("set 1 " + ids(line[1:]))

    def evaluate(self):
        total = 0
        for line in TEST:
            self.batch(line)
            total += float(self.send("loss"))
        return total / (len(TEST) * T)

    def generate(self, seed):
        rng = random.Random(seed)
        text = "a "
        while len(text) <= T:
            self.send("set 0 " + ids(text.ljust(T)))
            logits = json.loads(self.send(f"logits {len(text)-1}"))
            weights = [math.exp((x - max(logits)) / 0.8) for x in logits]
            text += rng.choices(ALPHABET, weights)[0]
            if text.endswith("\n"):
                break
        return text.rstrip()

    def close(self):
        self.send("quit")
        self.proc.wait()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    parser.add_argument("--steps", type=int, default=2000)
    parser.add_argument("--save", type=Path)
    parser.add_argument("--resume", type=Path)
    args = parser.parse_args()
    if args.steps < 0:
        parser.error("steps must be nonnegative")
    model = Model(args.binary.resolve())
    try:
        start = 0
        if args.resume:
            state = args.resume.read_text().strip()
            if "\n" in state:
                raise ValueError("expected a single snapshot")
            model.send("restore " + state)
            start = int(state.split()[1])
        print(f"{DIMS} parameters={PARAMS} train={len(TRAIN)} held_out={len(TEST)}")
        for i in range(start, start + args.steps + 1):
            if i in (start, start + args.steps) or i % 500 == 0:
                nll = model.evaluate()
                print(f"step={i} held_out_nats={nll:.6f} perplexity={math.exp(nll):.4f}")
            if i == start + args.steps:
                break
            # Deterministic sampling by absolute step also survives restarts.
            model.batch(random.Random(777 + i).choice(TRAIN))
            model.send("adamw 1 0.005")
        if args.save:
            args.save.write_text(model.send("snapshot") + "\n")
        for seed in range(3):
            print(model.generate(seed))
    finally:
        model.close()


if __name__ == "__main__":
    main()

"""Compare Tessera to Python with a local copy of Tiny Shakespeare."""

import hashlib
import json
from pathlib import Path
import random
import subprocess
import sys
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "examples" / "shakespeare.tes"
# Rows of a batch, and the tokens that each row predicts.
B, T = 4, 64
DIGEST = "86c4e6aa9db7c042ec79f339dcb96d42b0075e16b8fc2e86bf0ca57e2dc565ed"


def corpus(data):
    if hashlib.sha256(data).hexdigest() != DIGEST:
        raise ValueError("unexpected Tiny Shakespeare edition")
    text = data.decode("utf-8")
    split = len(text) * 9 // 10
    alphabet = sorted(set(text[:split]))
    ids = {c: i for i, c in enumerate(alphabet)}
    tokens = [ids[c] for c in text]
    return alphabet, tokens[:split], tokens[split:]


def windows_from_offsets(train, offsets):
    return [train[i:i+T+1] for i in offsets]


def run(binary, args, data, **options):
    return subprocess.run(
        [binary, *args], input=json.dumps(data), text=True, capture_output=True, **options
    )


def tessera(binary, data, entry=None):
    args = ["run", SOURCE, "-"]
    if entry is not None:
        args.extend(["--only", entry])
    return run(binary, args, data, check=True).stdout.strip()


def result(payload):
    return f"⟨result: Ok({payload})⟩"


def batch_record(offsets, windows):
    positions = list(range(T))
    rows = [
        f"⟨tokens: {window[:-1]} ∥ labels: {window[1:]} ∥ positions: {positions}⟩"
        for window in windows
    ]
    return f"⟨offsets: {offsets} ∥ rows: [{', '.join(rows)}]⟩"


def file_run(launcher, path, prompt, seed, step, **options):
    return subprocess.run(
        [launcher, path.parent, path.name, prompt, str(seed), str(step)],
        text=True, capture_output=True, **options
    )


def check(binary, launcher, path):
    data = path.read_bytes()
    alphabet, train, valid = corpus(data)
    alphabet_json = json.dumps("".join(alphabet))
    assert (len(alphabet), len(train), len(valid)) == (65, 1003854, 111540)
    byte_values = list(data)
    prepared = tessera(binary, [byte_values], "verifiedCorpus")
    assert prepared == result(
        f"⟨alphabet: {alphabet_json} ∥ train: {train} ∥ validation: {valid}⟩"
    )

    fixture = json.loads((ROOT / "tests/fixtures/shakespeare-python.json").read_text())
    step = fixture["step"]
    rng = random.Random(9001 + step)
    offsets = [rng.randrange(len(train) - T) for _ in range(B)]
    windows = windows_from_offsets(train, offsets)
    assert (offsets, windows) == (fixture["offsets"], fixture["windows"])
    assert tessera(binary, [train, offsets], "batchFromOffsets") == result(
        batch_record(offsets, windows)
    )

    root = {"generator": "philox4x32-10/1", "seed": 9001, "path": []}
    # Out-of-order requests and replay of an earlier step at the same root.
    for absolute_step in (step + 1, step, step + 1):
        request = {
            "sampler": {
                "version": "windows/1",
                "key": root,
                "corpus_len": len(train),
                "window_len": T + 1,
            },
            "positions": [{"step": absolute_step, "row": row} for row in range(B)],
        }
        response = run(binary, ["random", "windows", "-"], request, check=True)
        offsets = json.loads(response.stdout)
        expected = batch_record(offsets, windows_from_offsets(train, offsets))
        assert tessera(binary, [train, root, absolute_step], "batchAt") == result(expected)
        if absolute_step == step:
            prompt = "ROMEO:\n"
            prompt_ids = [alphabet.index(rune) for rune in prompt]
            assert file_run(launcher, path, prompt, root["seed"], step, check=True).stdout.strip() == result(
                f"⟨alphabet: {alphabet_json} ∥ trainLength: {len(train)} "
                f"∥ validationLength: {len(valid)} ∥ prompt: {prompt_ids} ∥ batch: {expected}⟩"
            )

    for prompt, error in (("", "EmptyPrompt()"), ("ROMEO:λ", "UnseenPrompt(6)")):
        rejected = file_run(launcher, path, prompt, root["seed"], step)
        assert rejected.returncode != 0 and not rejected.stdout
        assert f"entry returned Err({error})" in rejected.stderr

    with TemporaryDirectory() as directory:
        copy = Path(directory) / "corpus.txt"
        for contents, error in [
            (bytes([data[0] ^ 1]) + data[1:], "WrongEdition()"),
            (data + b"\n", "Read(LimitExceeded)"),
        ]:
            copy.write_bytes(contents)
            rejected = file_run(launcher, copy, "ROMEO:\n", root["seed"], step)
            assert rejected.returncode != 0 and not rejected.stdout
            assert f"entry returned Err({error})" in rejected.stderr


if __name__ == "__main__":
    check(sys.argv[1], sys.argv[2], Path(sys.argv[3]).absolute())

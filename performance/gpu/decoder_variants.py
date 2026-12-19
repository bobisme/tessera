"""Compare launch and product strategies, then check incremental scores."""
import os
from pathlib import Path
from statistics import median
import sys
from time import perf_counter

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "examples"))
from decoder import Decoder, T, corpus, window


def compare(binary, stacked):
    alphabet, train, _, _ = corpus()
    batch = window(train, 0)
    reference = None
    for tiles, graph in [(0, 0), (1, 0), (0, 1), (1, 1)]:
        os.environ.update(TESSERA_GPU_TILES=str(tiles), TESSERA_GPU_GRAPH=str(graph))
        model = Decoder(binary, alphabet, stacked)
        try:
            model.batch(batch)
            model.send("loss")
            rate = 0.0006 if stacked else 0.002
            elapsed = []
            for _ in range(10):
                start = perf_counter()
                model.send(f"adamw 16 {rate}")
                elapsed.append((perf_counter() - start) * 1e6 / 16)
            print(binary, "tiles", tiles, "graph", graph, "resident_us",
                  round(median(elapsed[1:]), 2))
            state = model.send("snapshot")
            if reference is None:
                reference = state
            assert state == reference, "optimizer or parameter mismatch"
            if tiles and graph:
                scores = [model.send(f"logits {i}") for i in range(T)]
                model.send("set 0 " + " ".join(["0"] * T))
                for i, token in enumerate(batch[:-1]):
                    assert model.send(f"append {i} {token}") == scores[i], i
                for length in (80, 240):
                    for cache in (False, True):
                        runs = [model.generate("alice was ", length, 0.8, cache=cache)
                                for _ in range(6)]
                        if not cache:
                            text = runs[0][0]
                        assert all(run[0] == text for run in runs)
                        print("length", length, "cache", cache, "chars/s",
                              round(median(run[1] for run in runs[1:]), 1))
        finally:
            model.close()


if __name__ == "__main__":
    compare(sys.argv[1], False)
    compare(sys.argv[2], True)

"""Small independent oracles for the proposed language, not Tessera tests.

Run from any directory with Python 3.11+. No network, toolchain or GPU needed.
"""

from collections import Counter, deque
from itertools import permutations
import json
from math import prod
from pathlib import Path
import statistics
import unittest


ROOT = Path(__file__).resolve().parents[2]


def instantiate(definition, arguments):
    """Bind repeated dimensions within a call; keep both origins on conflict."""
    bindings = {}
    for name, signature, shape in arguments:
        if len(signature) != len(shape):
            raise ValueError(f"{definition}: {name} rank")
        for axis, (symbol, extent) in enumerate(zip(signature, shape)):
            origin = f"{name} axis {axis}"
            previous, source = bindings.setdefault(symbol, (extent, origin))
            if previous != extent:
                raise ValueError(
                    f"{definition}: {symbol}={previous} from {source} "
                    f"conflicts with {symbol}={extent} from {origin}"
                )
    return {name: extent for name, (extent, _) in bindings.items()}


class DesignCases(unittest.TestCase):
    def test_tie_order_determination(self):
        top = list(permutations([5, 2, 3]))
        self.assertEqual({prod(order) for order in top}, {30})
        self.assertEqual({7 * order[0] for order in top}, {14, 21, 35})
        keys = [2, 3, 5, 7]
        counts = Counter(keys)

        def product(order, descending):
            return prod(sorted(order, key=counts.get, reverse=descending)[:3])

        orders = list(permutations(keys))
        shared = {product(t, True) - product(t, False) for t in orders}
        independent = {product(t, True) - product(u, False)
                       for t in orders for u in orders}
        self.assertEqual(shared, {0})
        self.assertIn(75, independent)

    def test_per_call_dimensions(self):
        def mean_call(module, n):
            return instantiate(f"{module}.mean", [("xs", "n", (n,))])

        first = mean_call("a", 2)
        self.assertEqual(mean_call("a", 3), {"n": 3})
        self.assertEqual(mean_call("b", 5), {"n": 5})
        self.assertEqual(first, {"n": 2})
        w = ("w", "kn", (3, 4))
        x = ("x", "mk", (2, 3))
        for callee in ("project", "p.project"):
            self.assertEqual(instantiate(callee, [w, x]), dict(m=2, k=3, n=4))
            with self.assertRaisesRegex(ValueError, "w axis 0.*x axis 1"):
                instantiate(callee, [w, ("x", "mk", (2, 5))])
            with self.assertRaisesRegex(ValueError, "x rank"):
                instantiate(callee, [w, ("x", "mk", ())])

    def test_statistics(self):
        xs = [1, 2, 3, 4, 5]
        self.assertEqual((statistics.mean(xs), statistics.pvariance(xs)), (3, 2))
        with self.assertRaises(statistics.StatisticsError):
            statistics.mean([])

    def test_word_count_and_spans(self):
        self.assertEqual(list(Counter("Β β A".lower().split()).items()),
                         [("β", 2), ("a", 1)])
        line = '  μ ← "a#b" # c'.encode()
        self.assertEqual(line[9:14], b'"a#b"')
        self.assertEqual(line.index(b"#", 14), 15)
        with self.assertRaises(UnicodeDecodeError) as error:
            "aλ".encode()[:-1].decode()
        self.assertEqual(error.exception.start, 1)

    def test_json(self):
        def unique(pairs):
            if len(dict(pairs)) != len(pairs):
                raise ValueError("duplicate")
            return dict(pairs)

        with self.assertRaisesRegex(ValueError, "duplicate"):
            json.loads(r'{"a":1,"\u0061":2}', object_pairs_hook=unique)
        with self.assertRaises(json.JSONDecodeError):
            json.loads("[1,]")
        value = json.loads('{"x":[1,true,null,9007199254740993]}')
        self.assertEqual(json.loads(json.dumps(value)), value)
        self.assertNotEqual(float(value["x"][-1]), value["x"][-1])

    def test_replacement(self):
        # Single-path model: visible namespace, durable namespace, staged data.
        def replace(fail_at, in_place=False):
            visible = durable = 1
            if in_place:
                visible = durable = None
            if fail_at == "write":
                return "failed", visible, durable
            staged = 2
            if fail_at == "rename":
                return "failed", visible, durable
            visible = staged
            if fail_at == "sync_dir":
                return "uncertain", visible, durable
            durable = visible
            return "ack", visible, durable

        self.assertEqual(replace("write", True), ("failed", None, None))
        for fault in ("write", "rename"):
            self.assertEqual(replace(fault), ("failed", 1, 1))
        self.assertEqual(replace("sync_dir"), ("uncertain", 2, 1))
        self.assertEqual(replace(None), ("ack", 2, 2))

    def test_admission(self):
        pending = deque(range(1, 22))
        active = {pending.popleft() for _ in range(4)}
        queue = deque(pending.popleft() for _ in range(16))
        self.assertEqual(list(pending), [21])
        active.remove(1)
        active.add(queue.popleft())
        queue.append(pending.popleft())
        self.assertEqual(len(active.union(queue)), 20)

    def test_replication(self):
        for deliveries in set(permutations([("B", 1), ("C", 2), ("C", 2)])):
            state = {"A": 2, "B": 2, "C": 1}
            self.assertNotEqual(len(set(state.values())), 1)
            for node, version in deliveries:
                state[node] = max(state[node], version)
            self.assertEqual(list(state.values()), [2, 2, 2])

    def test_training(self):
        for name, width, inputs in (("stacked", 16, 41), ("batched", 32, 42)):
            source = (ROOT / "examples" / f"{name}.tes").read_text()
            header = source.splitlines()[0]
            args, outputs = header.split("→")
            self.assertEqual(len(args.split("×")), inputs)
            self.assertEqual(len(outputs.split("∥")), 39)
            self.assertEqual(header.count(f"Matrix F32 d {width}"), 48)
            self.assertEqual(header.count(f"Matrix F32 {width} d"), 16)
        v, t, d, h, f = 65, 64, 256, 32, 768
        shapes = [(v, d), (t, d)] + (
            ([(d, h)] * 3 + [(h, d)]) * 4 + [(d, f), (f, d)]
        ) * 2 + [(d, v)]
        self.assertEqual(len(shapes), 39)
        self.assertEqual(sum(m * n for m, n in shapes), 1_098_240)
        tokens = list(range(300))
        rows = [tokens[i:i+t+1] for i in (0, 5, 100, len(tokens)-t-1)]
        self.assertEqual(sum(len(row[:-1]) for row in rows), 256)
        for row in rows:
            self.assertEqual(row[1:], [x + 1 for x in row[:-1]])


if __name__ == "__main__":
    unittest.main()

"""Write tests/fixtures/quantiles.json: NumPy's default (linear, type 7) quantiles."""
import json, sys
import numpy as np
rng = np.random.default_rng(20261221)
ps = [0.0, 1.0, 0.5, 0.25, 0.75, 0.9, 0.95, 0.99, 0.1, 1 / 3, 0.123456789]
sets = [[7.5], [1.0, 2.0], [2.0, 1.0, 3.0], [4.0, 1.0, 3.0, 2.0], [5.0] * 7,
        [0.1, 0.1, 0.1, 0.3], [-1.5, 0.0, -0.0, 2.5], [1e308, 1.7e308], [-1.7e308, -1e308, -1.2e308],
        [5e-324, 1e-323, 2e-323], [-1e16, 1.0, 1e16], [0.1, 0.2, 0.3, 0.4, 0.5, 0.6]]
for n in (2, 3, 4, 5, 10, 11, 100, 101, 257):
    sets.append(rng.normal(0, 1, n).tolist())
    sets.append((rng.lognormal(3, 2, n)).tolist())
    sets.append(rng.integers(-5, 5, n).astype(float).tolist())
cases = []
for xs in sets:
    q = np.quantile(np.array(xs), ps)
    assert np.isfinite(q).all(), xs
    cases.append({"xs": xs, "quantiles": q.tolist()})
json.dump({"numpy": np.__version__, "ps": ps, "cases": cases}, open(sys.argv[1], 'w'), separators=(',', ':'))
open(sys.argv[1], 'a').write('\n')

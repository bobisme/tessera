# /// script
# dependencies = ["polars==2.2.0", "duckdb==2.0.1", "numpy==2.5.5"]
# ///
"""Compare single-thread in-memory results and timings, excluding setup."""
import os
from pathlib import Path
import subprocess
from time import perf_counter_ns

os.environ["POLARS_MAX_THREADS"] = "1"
import duckdb
import numpy as np
import polars as pl

root = Path(__file__).resolve().parents[1]
exe = root / "target/performance/build/release/trial"
n = 1 << 20


def measure(label, query, expected):
    actual = query()
    np.testing.assert_array_equal(actual[np.argsort(actual[:, 0])], expected)
    samples = []
    for _ in range(11):
        start = perf_counter_ns()
        query()
        samples.append((perf_counter_ns() - start) / n)
    print(label, "p10, median, p90 ns/row", np.percentile(samples, [10, 50, 90]))


raw = subprocess.check_output([exe, "export"], text=True)
results = np.fromstring(raw, dtype=np.int64, sep=" ").reshape(-1, 4)
db = duckdb.connect(config={"threads": 1})
i = np.arange(n, dtype=np.uint64)
mix = i * np.uint64(0x9E3779B97F4A7C15)
for bits in (8, 16, 32):
    keys = ((mix ^ (mix >> 29)) >> (64 - bits)).astype(np.uint32)
    amounts = (i.astype(np.int64) * 73) % 257 - 128
    frame = pl.DataFrame({"k": keys, "v": amounts})
    plan = frame.lazy().filter(pl.col("v") > 0).group_by("k").agg(
        pl.len().cast(pl.Int64).alias("count"), pl.col("v").sum())
    db.execute("create or replace table t as select unnest($1) as k, unnest($2) as v",
               [keys, amounts])
    db.execute("prepare q as select k, count(*), sum(v)::bigint from t where v>0 group by k")

    def duck():
        return np.column_stack(list(db.execute("execute q").fetchnumpy().values()))

    expected = results[results[:, 0] == bits, 1:]
    measure(f"{bits} DuckDB", duck, expected)
    measure(f"{bits} Polars", lambda: plan.collect().to_numpy(), expected)

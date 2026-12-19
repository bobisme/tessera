# /// script
# dependencies = ["numpy==2.5.5", "polars==2.2.0", "duckdb==2.0.1"]
# ///
"""Supplementary in-memory scalar queries. Use taskset, as for the Rust trial."""
import os
from pathlib import Path
from statistics import median
from time import perf_counter_ns
import subprocess

os.environ["POLARS_MAX_THREADS"] = "1"
import duckdb
import numpy as np
import polars as pl

state = 17
values = []
for _ in range(4096):
    state = (state * 6364136223846793005 + 1) % (1 << 64)
    values.append((state >> 48) % 63 - 31)

x = np.array(values, dtype=np.int64)
db = duckdb.connect(config={"threads": 1})
v = pl.col("v")
cases = [
    ("log_distinct", len(set(values)), lambda: np.unique(x).size,
     v.n_unique(), "count(distinct v)", "≠∘⍷"),
    ("sparse_mass", None, lambda: np.abs(x).sum(), v.abs().sum(),
     "sum(abs(v))", "+´∘|"),
    ("distance_all", 2*(len(x)*sum(a*a for a in values)-sum(values)**2),
     lambda: 2*(x.size*(x*x).sum()-x.sum()**2),
     2*(pl.len().cast(pl.Int64)*(v*v).sum()-v.sum()*v.sum()),
     "2*(count(*)*sum(v*v)-sum(v)*sum(v))", "{2×((≠𝕩)×+´×˜𝕩)-×˜+´𝕩}"),
]


def measure(query):
    assert int(query()) == expected
    samples = []
    for _ in range(9):
        start = perf_counter_ns()
        for _ in range(64):
            query()
        samples.append((perf_counter_ns()-start)/64000)
    return round(median(samples), 3)


for name, expected, numpy, expr, sql, bqn in cases:
    if name.startswith("sparse_"):
        x = np.where(np.arange(4096) % 13 == 0, values, 0)
        expected = sum(abs(int(a)) for a in x)
    else:
        x = np.array(values, dtype=np.int64)
    plan = pl.DataFrame({"v": x}).lazy().select(expr)
    db.execute("create or replace table t as select unnest($1) v", [x])
    db.execute("prepare q as select " + sql + " from t")
    times = [measure(numpy), measure(lambda: plan.collect().item()),
             measure(lambda: db.execute("execute q").fetchone()[0])]
    script = Path("target/frozen/compare.bqn")
    data = "‿".join(str(a).replace("-", "¯") for a in x)
    script.write_text(f"""x ← {data}
F ← {bqn}
! {expected}=F x
•Show 1000000×4⊑∧{{𝕩 ⋄ 2048 F •_timed x}}¨↕9
""")
    times.append(float(subprocess.check_output([os.getenv("BQN", "BQN"), script])))
    print(name, *times)

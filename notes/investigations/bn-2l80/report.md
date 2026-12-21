# Where time goes before a text program runs

**Final.** Case `case-20m`. Reviewed only by its author, in the same session (low independence); no one else has checked it.

The interpreter previously formatted JSON integer values as decimal strings
and parsed them again. Reading an exact signed integer directly reduced
median conversion time on both position-list workloads (`concl-2ri`).
The fast path still checks declared ranges. Other representations follow
the original conversion path. No sequence layout changed.

| Workload | Conversion µs, before → after | Full call µs, before → after | Faster full calls |
|---|---:|---:|---:|
| 16,384 Unicode lookups | 611 → 301 | 1,461 → 1,179 | 3/5 |
| 2,048 selected log lines | 272 → 242 | 970 → 942 | 3/5 |
| Three lookups | 0.240 → 0.137 | 1.154 → 0.713 | 4/5 |
| String-only field count | 1.27 → 1.29 | 121 → 123 | 0/5 |

Conversion improved in five pairs for Unicode lookups (`obs-csu`) and
four for [log selection](../../../examples/log-selection.tes) (`obs-2b3`).
Even after the change the gather took 1,179 µs from raw JSON, 813 µs
from parsed JSON and 494 µs from prepared Tessera values. The log workload
took 942, 746 and 510 µs respectively. For the string-only control,
parsing alone took 75 µs and conversion took 1.29 µs (`obs-2nm`).

## Method and limits

The [trial](../../../src/composite/scalars/admission_trial.rs) compares
the same evaluator and output renderer at all three entry points. The
prepared path reuses typed arguments in the test harness only. Each run
checks rendered output and warnings against source execution. Separate
parse and conversion measurements include dropping their results. These
medians need not add up. Prepared timings also varied. These data do not
establish a general speedup or a cause for the control regression.

The first pair used the release test binaries built at `ba0f37a9` and
`7346ec35`. Four additional pairs alternated which ran first. Each
process ran 15 rotating calibrated batches pinned to CPU 7 on a Threadripper
9970X. [Medians](medians.tsv) summarize the five process medians per version.
The four inputs are synthetic. Run the current version with:

```sh
cargo test --release --lib compare_admission_paths --config 'target.x86_64-unknown-linux-gnu.runner=["taskset","-c","7"]' -- --ignored --nocapture --test-threads=1
```

Run `python notes/investigations/bn-2l80/summarize.py` to reproduce the
summary from the ten saved test outputs.

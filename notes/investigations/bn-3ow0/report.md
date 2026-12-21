# Searching log lines for any of three markers

**Final.** Case `case-zpo`. Reviewed only by its author in the same session (low independence); no independent review.

The [ordered map](../../../examples/log-markers.tes) asks whether each line
contains `ERROR`, `WARN` or `FATAL`. Fusing the predicate reduced median
full-call time in all six workloads. The fastest Rust implementation remained
ahead in each. Sharing the search itself helped on three workloads
(`concl-3nq`).

| Batch | Source µs | Fused µs | Best Rust µs | Full speedup | Separate/shared scan time |
|---|---:|---:|---:|---:|---:|
| Short misses | 1682.65 | 38.53 | 14.31 | 43.67× | 1.83× |
| Early hits | 718.35 | 40.31 | 15.87 | 17.82× | 0.70× |
| Rare hits | 1738.80 | 45.39 | 21.31 | 38.31× | 0.85× |
| Long misses | 3046.66 | 739.50 | 393.06 | 4.12× | 4.48× |
| Common initials | 1775.48 | 62.51 | 37.35 | 28.40× | 0.90× |
| Repository choices log | 192.59 | 6.37 | 2.31 | 30.22× | 4.10× |

The last column compares two Rust loops over prepared strings. Below one
means the shared search lost. Early and rare hits favored separate searches
(`obs-1f4`). Long misses and the 51-line repository log favored sharing
(`obs-241`). The other five batches contain 512 synthetic lines each.
The repository log is a short tab-separated file with no matches.

The [first trial](initial.tsv) checked up to four candidate starts before
switching to unprepared searches. On repeated `EFW` that took 3.52 times
as long as separate prepared searches (`obs-20l`). The [revised scan](../../../src/composite/scalars/data_plan/markers/scan.rs)
skips lines shorter than every marker and searches once for any initial
byte. At the first candidate it uses prepared searches on the remaining
suffix. On `EFW` it still took 1.11 times as long as separate searches.

The interpreter also avoids repeatedly encoding each line and constructing
unused spans. For rare hits, allocation requests fell from 30,170 to 1,064.
The full-call gains cannot be attributed to scan sharing alone.

## Scope and reproduction

The [recognizer](../../../src/composite/scalars/data_plan/markers.rs) checks the
complete expansion of two or three literal `find` predicates joined by OR.
Changes to the standard library expansion may disable recognition. Empty
needles always match. Only presence is observable. Returning spans, dynamic
needles, fallible branches and the existing fused filter retain their
original paths. Inspection, metering and strict verification use source
execution. Native lowering is unchanged. Tests compare against the source
interpreter; there is no Lean certificate.

```sh
cargo run --release --example marker_benchmark --config 'target.x86_64-unknown-linux-gnu.runner=["taskset","-c","7"]'
```

The [benchmark](../../../examples/marker_benchmark.rs) checks equal results,
rotates six paths over twelve calibrated batches on CPU 7, and counts
allocation separately. Full calls include JSON input and formatted output.
Rust uses the faster median of independent prepared `memmem` finders and
the shared algorithm. Initial version `13c3c99e`, [final measurements](results.tsv)
at `e9d5b978`. One run per version, no confidence intervals. Planning and
search preparation are excluded.

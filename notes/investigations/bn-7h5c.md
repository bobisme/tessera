# Excluding log records by substring

**Final.** Case `case-2on`, conclusion `concl-161`, validated by self-review in the same session (`rev-215`).

The interpreter now recognizes a single `text.find(line, query) = None()`.
It keeps rows where the prepared search fails. An empty query matches every
row, including empty rows, so the filter returns an empty sequence.

## Single-core measurements

The revised interpreter won all 75 paired comparisons. Rust had lower
medians throughout. Times below are microseconds per call on 512 lines.

| Operation | Rows kept | Previous | Revised | Rust | Speedup |
|---|---:|---:|---:|---:|---:|
| Boolean map, `ERROR` (`obs-28a`) | 506 true | 579.79 | 39.13 | 17.67 | 14.82× |
| Filter, `ERROR` (`obs-3ke`) | 506 | 592.72 | 42.12 | 25.86 | 14.07× |
| Filter, `INFO` (`obs-3ke`) | 6 | 705.94 | 12.25 | 9.36 | 57.63× |
| Filter, `DEBUG` (`obs-3ke`) | 512 | 587.62 | 42.06 | 25.93 | 13.97× |
| Count, `ERROR` (`obs-2rq`) | 506 | 607.48 | 11.93 | 9.25 | 50.92× |

Count allocation calls fell from 10,326 to 31 for `ERROR`. Filter and count
also benefit from borrowing split records. The map takes an array of strings.
[All timings](bn-7h5c/medians.tsv) include two-line and Unicode inputs.

## Scope and reproduction

Reused plans and synthetic logs only. Literal exclusion was tested for correctness but not timed.
[Tests](../../tests/log_markers.rs) cover strict execution, mixed comparisons,
lazy failures, duplicate rows and Unicode. Native lowering is unchanged.
There is no Lean certificate for this rewrite.

```sh
cargo run --release --example query_benchmark --config 'target.x86_64-unknown-linux-gnu.runner=["taskset","-c","7"]' -- --exclude
python notes/investigations/bn-7h5c/summarize.py
```

The [benchmark](../../examples/query_benchmark.rs) checks rendered results
against Rust and the interpreter with data optimizations disabled. It times
JSON input, query preparation, execution and formatting. Allocation counts
come from separate runs. Five process pairs alternated order on CPU 7 at
`7205a854` and `bc2be85d`. The summary uses medians of process medians and
the revised Rust control. Any unequal answer or reversed pair would change
the conclusion.

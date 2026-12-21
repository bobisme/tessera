# Excluding two or three substrings from log records

**Final.** Case `case-2mz`, conclusion `concl-3d6`, validated by self-review in the same session (`rev-48p`).

The interpreter now treats “no DEBUG and no TRACE” as the complement of
“DEBUG or TRACE”. It checks each predicate and connective before using
the shared literal search. A third exclusion works the same way.

## Single-core results

The revised interpreter won all 80 paired comparisons. Prepared Rust had
lower medians in all 16 cases. Synthetic logs and reused plans only.
Timings include borrowed splitting and output handling.

Median microseconds per invocation for 512 lines:

| Exclusions | Operation | Survivors | Previous | Revised | Rust | Speedup |
|---|---|---:|---:|---:|---:|---:|
| DEBUG, TRACE (`obs-cv5`) | Filter | 506 | 1,216.22 | 71.13 | 54.36 | 17.10× |
| DEBUG, TRACE | Filter | 6 | 1,009.49 | 14.84 | 10.79 | 68.03× |
| DEBUG, TRACE | Count | 506 | 1,164.42 | 15.25 | 11.47 | 76.37× |
| DEBUG, TRACE, INFO (`obs-1hn`) | Filter | 506 | 1,762.09 | 83.74 | 62.66 | 21.04× |
| DEBUG, TRACE, INFO | Filter | 6 | 1,301.84 | 16.02 | 11.74 | 81.24× |
| DEBUG, TRACE, INFO | Count | 506 | 1,722.64 | 16.67 | 12.91 | 103.36× |

For the last row, allocation calls fell from 29,666 to 29. Counting avoids
building the output sequence. [All results](bn-25ui/medians.tsv) include
two-line inputs and repeated near-matches where every row survives.

## Reproduction

```sh
cargo run --release --example noise_benchmark --config 'target.x86_64-unknown-linux-gnu.runner=["taskset","-c","7"]'
python notes/investigations/bn-25ui/summarize.py
```

The [benchmark](../../examples/noise_benchmark.rs) checks rendered answers
against the interpreter with data optimizations disabled and Rust with
prepared `memmem` finders. JSON input and formatting are timed. Allocation
counts come from separate calls. Five process pairs alternated order on
CPU 7 at `1c7a562c` and `87604312`. The summary compares medians of process
medians, using the revised binary for Rust. A reversed pair or an unequal
answer would change the conclusion.

[Tests](../../tests/log_markers.rs) cover empty and duplicate markers,
Unicode overlap, inspection, strict execution and lazy failures. Mixed
comparisons retain source evaluation. Native lowering is unchanged.
This rewrite has no Lean certificate.

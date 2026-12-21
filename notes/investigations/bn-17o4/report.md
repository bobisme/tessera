# Counting matching records in a UTF-8 string

**Final.** Case `case-w6g`. Reviewed only by its author in the same session (low independence); no independent review.

On 1,024 mixed log lines, the [example](../../../examples/log-records.tes)
took 52.94 µs including JSON decoding, down from 85.75 µs. Allocation
requests fell from 1,064 to 31 (`obs-1wi`, `obs-3nv`). The previous
interpreter already counted matches directly but allocated each input
record. The revised interpreter borrows the records during that scan.

| Input | Prior µs | Borrowed µs | Rust µs | Speedup | Requested bytes saved |
|---|---:|---:|---:|---:|---:|
| Two short records | 1.95 | 1.77 | 0.09 | 1.10× | 672 |
| Mixed, newline | 85.75 | 52.94 | 45.33 | 1.62× | 460,848 |
| Mixed, `💡λ` separator | 94.84 | 53.63 | 50.39 | 1.77× | 460,848 |
| Repeated newlines | 81.37 | 17.27 | 11.97 | 4.71× | 1,097,432 |
| Dense hits, CRLF | 55.69 | 22.63 | 18.12 | 2.46× | 564,952 |
| One 128 KiB record | 23.01 | 22.84 | 25.98 | 1.01× | 131,608 |

Both mixed cases improved in all three pairs (`obs-1ig`). The single
record showed little change and was the only case faster than the
measured Rust baseline (`obs-m2f`, `concl-pr4`). No confidence intervals.
The single-record case lost one pair.

## Scope

The planner checks the `text.split` result wrapper and every use of
the sequence before delaying the split. The original empty-separator
error and propagation steps run unchanged. Splitting on the exact
delimiter preserves empty records and prevents cross-record matches.
Sharing the records, observing execution, metering or strict verification
keeps the source split. [Tests](../../../tests/log_markers.rs) compare
reference and strict execution with the optimized path. No Lean
certificate was added. Native lowering is unchanged.

## Reproduction

The [benchmark](../../../examples/log_records_benchmark.rs) checks rendered
answers against Rust `str::split` and three prepared `memmem` finders.
Each process rotates source, planned and Rust paths over twelve calibrated
batches with allocation counting in a separate pass. Planning is excluded.
All inputs are synthetic. Three pairs alternated the order of the prior
(`e6c44325`) and revised (`4d74a4c8`) release binaries on CPU 7.
[Results](medians.tsv) compare the medians of process medians; the Rust
column uses the revised binary. Requested bytes are cumulative.

```sh
cargo run --release --example log_records_benchmark --config 'target.x86_64-unknown-linux-gnu.runner=["taskset","-c","7"]'
python notes/investigations/bn-17o4/summarize.py
```

The second command recomputes the summary from the six retained TSVs.

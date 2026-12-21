# Runtime substring queries on UTF-8 log records

**Final.** Case `case-28d`, answer `concl-1e9`. Validation rests on a self-review in the same session (`rev-13d`). No one else has reviewed the results.

Preparing a search at most once per ordered map reduced full-call time in
all 75 paired comparisons. Rust remained faster on every input. The eager
run is a single diagnostic. Synthetic inputs and a reused plan limit generalization.

## Results

Median microseconds per invocation, previous → revised. The Boolean map
takes an array of strings. Filter and count take a multiline string and a
separator. Every call supplies its query as a string argument.

| Input | Boolean map (`obs-28m`) | Filter (`obs-2ff`) | Count (`obs-1tz`) |
|---|---:|---:|---:|
| Two lines, `WARN` | 4.67 → 1.45 | 4.29 → 2.07 | 5.70 → 2.00 |
| Six `ERROR` hits in 512 rows | 656.44 → 38.41 | 660.31 → 20.61 | 826.62 → 20.55 |
| 512 rows, `λ文` | 638.50 → 38.89 | 858.70 → 20.67 | 842.57 → 20.32 |
| 512 rows, 256-byte query | 1,147.02 → 162.03 | 1,604.33 → 181.87 | 1,588.86 → 167.99 |
| Two short lines, 8 KiB query | 8.03 → 1.69 | 9.79 → 2.91 | 9.81 → 2.99 |

[All comparisons](bn-1x8a/medians.tsv) include Rust timings and allocation
calls. Filter and count also gain the existing borrowed split optimization.
These gains include avoiding interpreter work and intermediate sequences.

## Why preparation waits

The first version prepared the query even when every row was shorter.
On the oversized Boolean map, its first planned time doubled. The raw
columns below are entry, input, path, allocation calls, requested bytes and
nanoseconds.

`Initial attachment` lines 14–16 (`obs-1du`):
```text
flags	oversize	source	62	41199	8019
flags	oversize	planned	62	41199	8032
flags	oversize	rust	6	8324	17560
```

`Eager query trial / eager.tsv` lines 14–16 (`obs-1rh`):
```text
flags	oversize	source	62	41199	7173
flags	oversize	planned	24	22261	16418
flags	oversize	rust	6	8324	15491
```

The final interpreter and Rust control prepare the finder when the first
row has enough UTF-8 bytes. The query must be defined outside the current
map body. Each invocation borrows its own input, so a surrounding map can
change the query. [Tests](../../tests/log_markers.rs) compare changing and
empty queries, Unicode, nested maps, inspection and lazy failures against
source execution. Native lowering is unchanged. There is no Lean certificate.

## Reproduction

```sh
cargo run --release --example query_benchmark --config 'target.x86_64-unknown-linux-gnu.runner=["taskset","-c","7"]'
python notes/investigations/bn-1x8a/summarize.py
```

The [benchmark](../../examples/query_benchmark.rs) checks rendered answers
and rotates three paths over twelve calibrated batches. JSON, query setup
and output formatting are timed. Allocation is counted separately. Five
process pairs alternated order on CPU 7. The summary compares medians of
process medians at `d0dc62e9` and `1c108d6f`, using the revised binary for
Rust. The [eager trial](bn-1x8a/eager.tsv) at `36bec357` is separate.
Unequal results or reversed paired times would change the conclusion.

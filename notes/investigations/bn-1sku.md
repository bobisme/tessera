# Dense log counts: adjacent timings and matched Rust searches

**Final.** Case `case-3r5`, conclusion `concl-11z`. Validation rests on
self-review in the same session (`rev-2a3`).

The original 31% newline slowdown on CPU 7 **did not repeat**. The newer
interpreter won 79 of 80 adjacent comparisons. Running a competing thread
on the same physical core slowed both interpreters and Rust enough to
explain a reversal of that size. We cannot identify the original cause.

## Rechecking the original change

In the [original five pairs](bn-1sku/prior.tsv), the interpreter median
rose from 12.20 to 15.99 µs. The Rust control rose from 9.42 to 15.59 µs.
The interpreter took fewer multiples of the Rust time in each revised run
(`obs-dbx`). This prompted shorter comparisons with explicit load control.

CPU 7, 512 newline-separated records, 506 retained (`obs-2l9`):

| Added sibling load | Old µs | New µs | Rust split µs | Rust matched µs | New wins |
|---|---:|---:|---:|---:|---:|
| None | 11.71 | 10.35 | 9.48 | 7.72 | 39/40 |
| Busy thread | 21.53 | 18.92 | 18.47 | 14.42 | 40/40 |

The median paired old/new wall ratios were 1.134 and 1.138. Ratios of
scheduled CPU time were 1.135 and 1.138. The increased time under load
also occurred while scheduled, consistent with competition for resources
on the same core. [All initial results](bn-1sku/summary.tsv) compare
`35db1b44` with `52f634b8`. Matched Rust uses the same ASCII `memchr`
boundaries, prepared finders and predicate order as the newer interpreter.

## What changed for longer separators

The initial comparison found repeatable CRLF and Unicode losses without
added load. Scanning for the first separator byte helped both but cost
7–9% on `EZ`, where each `ERROR` creates a false candidate (`obs-1bf`).
The [chosen implementation](../../src/composite/scalars/data_plan/markers.rs)
samples up to 128 bytes and searches for the less frequent endpoint of
a two- to four-byte separator. Only full, non-overlapping UTF-8 matches
split records. One-byte and longer-than-four-byte paths retain their
previous algorithms.

Median paired speedups against `52f634b8`, across three CPUs and two
load states ([results](bn-1sku/final-summary.tsv), `obs-27p`):

| Separator | Speedup range |
|---|---:|
| Newline | 0.986–1.002× |
| Vertical bar | 0.997–1.028× |
| CRLF | 1.124–1.173× |
| `💡` | 1.275–1.338× |
| `EZ` | 1.226–1.328× |
| `💡λ` | 1.005–1.030× |

Newline was up to 1.4% slower. Matched Rust was faster in all 36 groups;
Tessera took 1.19–1.50 times as long. A [byte-range variant](bn-1sku/bytes-summary.tsv)
lost on newline, vertical bar and the long separator on all three CPUs
without added load (`obs-aly`). Its [patch](bn-1sku/bytes.patch) is retained.

## Method and limits

No scheduling history for the original runs. No added load still permits
unrelated machine activity. A fixed synthetic log cannot establish production
throughput. A different distribution after the sample could make the chosen
endpoint less useful. A repeated large newline loss in adjacent comparisons
or any disagreement with source execution would change the conclusion.

The [worker](../../examples/record_count_probe.rs) checks the rendered count
before timing. Each batch measures 256 calls including JSON admission and
formatting, excluding planning. Persistent workers alternate order, with
two warmup rounds per block. Four blocks use no added load, load, load,
then no added load. Each CPU runs alone in sequence. The controller reads
Linux `schedstat` around each request; these counters include pipe handling.
Times in the table are medians; ratios are medians of paired ratios.

Reproduce from the repository root on a Linux host with the listed SMT
siblings and the original Git objects available. Choose fresh output paths;
the runner refuses overwrites. The candidate build overlays only the marker
module on `52f634b8` to exclude concurrent changes.

```sh
d=notes/investigations/bn-1sku
workers=$(bash "$d/build.sh")
python "$d/run.py" "$workers" target/recheck.tsv
workers=$(bash "$d/build.sh" --candidate)
python "$d/run.py" "$workers" target/recheck-short.tsv --candidate
python "$d/summarize.py"
python "$d/summarize.py" --final
```

The last commands summarize the retained `batches.tsv` and `final.tsv`.
Use `--candidate` for the first-byte trial and `--bytes` for the byte-range
trial. [Tests](../../tests/log_markers.rs) check empty fields, partial and
overlapping matches, Unicode and separator errors. No Lean certificate
was added.

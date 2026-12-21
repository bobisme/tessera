# Two runtime substring queries

**Final.** Case `case-38d`, conclusion `concl-4fx`, validated by self-review in the same session (`rev-6o0`).

The [interpreter](../../src/composite/scalars/data_plan/markers.rs) now
checks each operand separately. A required and a forbidden query can both
change on every invocation. Each search waits for a sufficiently long row
that reaches its predicate. The second test runs only if the first passes.

## Results

The revised interpreter won 269 of 270 final runtime comparisons across
three CPUs (`obs-2ev`, `obs-1zi`). The one loss was counting two rows with
an 8 KiB second query skipped by the first predicate. All runtime medians
improved. These were single-threaded runs on a shared machine. Plans were
reused. Slot initialization and ASCII splitting also changed, so timings
do not isolate query preparation.

Median microseconds per call with the required query first, across five
process pairs on each CPU:

| Workload | CPU 7 before → after | CPU 9 before → after | CPU 10 before → after |
|---|---:|---:|---:|
| Filter two rows | 6.18 → 2.22 | 5.63 → 1.52 | 5.73 → 1.52 |
| Filter 506 of 512 | 1,395.53 → 67.83 | 1,347.34 → 74.01 | 1,410.06 → 67.71 |
| Filter 6 of 512 | 1,406.13 → 13.20 | 1,418.58 → 13.45 | 1,452.81 → 13.02 |
| Count held-out descriptions | 823.73 → 35.23 | 681.88 → 35.04 | 689.92 → 35.71 |

Of 504 task descriptions, 26 contained `array` and 16 of those omitted
`native`. Counting took 33 allocation calls, down from 10,837. The Rust
control used lazy finders and `str::split`, while Tessera used `memchr`
for single-byte separators. The close description timings do not establish
a general advantage over Rust.

## Literal controls and regressions

The first implementation slowed the tiny literal filter on all three
CPUs (`obs-29j`). Isolating the finder storage and checking the first
literal length did not resolve it. Direct initialization of empty scalar
slots and character splitting improved tiny controls. The final version
uses ASCII byte boundaries and retains string splitting for other separators.

Eleven of twelve final literal control medians improved. On CPU 7, dense
literal count rose from 12.20 to 15.99 µs despite winning three of five
pairs. CPUs 9 and 10 improved by factors of 1.14 and 1.14. A repeatable
regression across cores or an unequal answer would change the conclusion.
The remaining timing uncertainty is tracked in `bn-1sku`.

## Reproduction

Build the [benchmark](../../examples/dual_query_benchmark.rs) in release
mode at `35db1b44` and `52f634b8`, saving each executable separately.
From the repository root with the pinned Git history available:

```sh
python notes/investigations/bn-uj0c/repeat.py BEFORE AFTER 7 rerun
python notes/investigations/bn-uj0c/summarize.py rerun7
```

The script alternates process order and includes `--history`, which reads
descriptions at `b04a8c3868e2` outside timing. The sample was first run
after the initial implementation and reused for revisions. JSON, query
preparation, execution and rendering are timed. Allocation is counted
separately. Each path is checked against Rust and disabled optimization.

[All comparisons](bn-uj0c/comparisons.tsv) list the initial version
(`cpu`, `e226dd99`), isolated finders (`revised`, `3b159bb2`), character
splitting (`char`, `a4ff5557`) and final version. Initial CPU 7 data is in
the root of the results directory. Other runs use the stage and CPU number.

[Tests](../../tests/log_markers.rs) cover nested scopes, changing queries,
empty and oversized strings, Unicode, inspection and lazy failures. Native
lowering is unchanged. This rewrite has no Lean certificate.

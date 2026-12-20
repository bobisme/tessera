# Wavelet matrices on held-out slice queries

A wavelet matrix repaid its build cost on both draws of 96 and 384 long rank-band
queries. At 384 it was 4.1–4.5× faster than tuned single-core Rust. At the same
query count on short windows, building it was 17–18× slower. For contrast, the
index won narrowly at 2,048 queries on one core and lost on four. The shared
visit-count guard missed wins and chose losing plans, so this stays opt-in.

This extends the [Python wavelet trial](../verification/16_compressed_arrays.py),
which timed one repeated median against sorting, with two new helper
compositions and native Rust baselines:

- **Tail band:** select two independently drawn order statistics in a slice,
  then count the values between them, including both bounds and their ties.
- **Contrast:** count values in a closed band in two independently drawn
  windows, then return both counts and their signed difference.

Both operate on immutable signed integers. The rank index preserves value
ordering by translating values to unsigned offsets. It serves both helpers
without sorting or decoding raw slices. The direct Rust plans use sorting and
scans (`simple`), or reusable selection scratch and overlap-aware scans
(`tuned`). Every path validates windows, ranks and bands in request order.
`forced` always attempts the range guard. `guarded` only attempts it at
at least 32 window visits per input row. If the span does not fit in 16 bits or
the length exceeds the rank counter limit, both use tuned direct execution.

## Single core

Median **µs per batch**, first holdout. All four plans include result and
scratch allocations, checks, and any construction and conversion. They start
with the same in-memory `i64` input and return the same ordered answers.

| Workload | Queries | Simple | Tuned | Forced | Guarded |
|---|---:|---:|---:|---:|---:|
| Tail, single | 1 | 54.6 | 19.1 | 860 | 19.1 |
| Tail, long | 16 | 759 | 182 | 870 | 169 |
| Tail, long | 96 | 5,099 | 1,174 | 985 | 1,166 |
| Tail, long | 384 | 20,557 | 4,648 | 1,044 | 1,048 |
| Tail, short | 384 | 63.8 | 60.4 | 1,053 | 53.2 |
| Contrast, 12-bit | 24 | 35.7 | 31.1 | 2,328 | 31.1 |
| Contrast, 12-bit | 256 | 417 | 346 | 2,366 | 2,370 |
| Contrast, 12-bit | 2,048 | 3,173 | 2,720 | 2,550 | 2,550 |
| Contrast, 4-bit | 256 | 419 | 348 | 704 | 708 |
| Contrast, signed outlier | 256 | 431 | 347 | — | 349 |

[First holdout](representation/holdout-1-single.tsv) ·
[Second holdout](representation/holdout-2-single.tsv).
These bound a sampled crossover for long tail windows between 16 and 96
queries, and for 12-bit contrast between 256 and 2,048. They do not give the
first winning query count. The second draw repeated both directions; the
96-query tail win shrank from about 16% less time to 4%. At 256 contrasts the
heuristic picked a plan that took 6.8–7.2× as long as tuned direct for 12-bit,
and 2.0–2.1× as long for 4-bit. The wide outlier was correctly declined; its
standalone range guard measured about 2 µs.

## Build, allocations and startup

For the first-seed tail at 384 queries, validation took 0.22 µs, range discovery
1.21 µs, packing 1.56 µs, build and drop 954 µs, and the resident batch 44.3 µs.
The 2,048-query contrast figures were 1.85, 1.97, 2.64, 2,336 and 199 µs.
These are independent timings with different cache states; don't add their
medians as if they came from one run. Resident timing includes output
allocation but excludes validation, discovery and construction.

The 10-bit, 12-bit and 4-bit indexes retain 62,040, 148,176 and 49,392 bytes of
vector capacity across 21, 25 and 9 nonempty buffers, respectively. Add two
`n`-element `u16` buffers during build: the corresponding peak index-and-build
payloads are 193,112, 410,320 and 311,536 bytes. These are capacity figures,
not process RSS or allocator instrumentation. They exclude the raw input,
request and answer vectors and allocator metadata. Direct contrast uses no
slice scratch; direct tail has one sort copy per query or a growing reusable
selection buffer per worker. None of those allocations is subtracted from
the full-path timings.

Fresh process, warm filesystem, first seed: [tail](representation/process-tail.tsv)
took 0.766 ms tuned and 1.667 ms forced; [contrast](representation/process-contrast.tsv)
took 4.136 ms tuned and 3.981 ms forced. The `noop` process took 0.305–0.334 ms.
Process results include pipe transfer, text parsing and formatting; input
generation is outside timing. A separate rebuild of the standalone runner
with warm toolchain files took 0.88 s median (five runs, 0.85–0.93 s).

## Four workers

Four physical cores, scoped threads per batch, same inputs. First holdout
medians in **µs per batch**. Index construction stays serial. The first row
only has one request and therefore spawns one worker.

| Workload | Simple | Tuned | Forced | Resident |
|---|---:|---:|---:|---:|
| Tail, single | 77.5 | 32.7 | 978 | 10.4 |
| Tail, 96 long | 1,488 | 369 | 1,003 | 30.7 |
| Tail, 384 long | 5,389 | 1,234 | 1,024 | 47.6 |
| Contrast, 256 | 141 | 137 | 2,381 | 36.0 |
| Contrast, 2,048 | 852 | 730 | 2,521 | 87.4 |

[First holdout](representation/holdout-1-parallel.tsv) ·
[Second holdout](representation/holdout-2-parallel.tsv).
At 2,048 contrasts four-worker tuned direct was 3.7–4.1× faster than its own
single-core run. Parallel resident query execution helped there but did not
repay the build. Smaller resident batches paid thread startup without a
corresponding gain. No persistent pool was measured.

## Reproduce

Linux, shared AMD Ryzen Threadripper 9970X, rustc 1.100.1
(`20ddd0171`, LLVM 23.1.5), `-C opt-level=3 -C target-cpu=native`. The single
CPU was 8; CPUs 8, 10, 12 and 14 are distinct physical cores. Adapt affinity to
your host. The two seeds were drawn from the OS after freezing the
[runner and protocol](representation/protocol.md) at `a50dae5`.

```sh
mkdir -p target/representation/tmp
export TMPDIR="$PWD/target/representation/tmp"
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2

rustc --edition=2024 --test -D warnings performance/representation.rs \
  -o target/representation/test
target/representation/test
rustc --edition=2024 -D warnings -C opt-level=3 -C target-cpu=native \
  performance/representation.rs -o target/representation/bench

bin=target/representation/bench
for seed in 8552819025718546966 3482606908502724649; do
  taskset -c 8 "$bin" bench "$seed" 1
  taskset -c 8,10,12,14 "$bin" bench "$seed" 4
done
taskset -c 8 python3 performance/representation/process.py "$bin" tail-cold 8552819025718546966
taskset -c 8 python3 performance/representation/process.py "$bin" contrast-many 8552819025718546966
"$bin" once forced < performance/representation/queries.txt
```

The [fixtures](representation/queries.txt) and Rust tests cover ties, empty
windows, bit-word boundaries, signed limits, checked failures, results in
request order and wide-span fallback. The benchmark also compares all plans
on every generated batch before timing. This is empirical, not a proof.

The tested guard considers neither operation cost nor worker count. The
baseline is tuned **direct** Rust; separate alternatives such as an offline
range-count sweep, another rank index, coordinate compression and incremental
updates were not measured. The trial excludes compiler integration, user
workloads, production input formats, CUDA and whole-process memory. The small
contrast win and sampled crossovers should not be used as machine-independent
default thresholds. See the [checked investigation](../notes/investigations/bn-2f2h.md).

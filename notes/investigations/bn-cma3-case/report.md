# How does flat segmented storage compare with nested interpreter loops on ragged text histories?

**Final.** Case `case-174`, closed. Answer `concl-1np`, validated by a same-session self-review (`rev-2uo`).

## Summary

Both segmented paths used fewer allocation calls and requested fewer bytes than nested Tessera loops. Their release medians were faster in these two synthetic workloads, including JSON admission and result construction.

- Many short segments: nested **1.819**, pack then run **2.043**, flat input **2.406** million input values/s (`obs-2b0`).
- Skewed lengths: nested **2.406**, pack then run **2.467**, flat input **2.644** million input values/s (`obs-3is`). In the unoptimized run, packing was slower than nested loops (`obs-2eq`).

**What to do:** Use the flat entry when offsets already arrive with the values. Include packing in the measurement when they do not.

## Findings

### 1. Both modes reduced allocation requests

The [benchmark](../../../tests/segmented_benchmark.rs) runs three [interpreted entries](../../../performance/segmented/loops.tes). Each maps text to Unicode scalar counts, scans the counts from zero within each segment and reduces each segment to a total. Nested and packed take identical nested JSON. The flat entry takes offsets and a flat value array.

| Workload | Entry | Median ms | Allocation calls | Bytes requested |
|---|---|---:|---:|---:|
| 4,096 segments, 16,380 values | Nested | 9.005 | 62,793 | 29,967,552 |
| | Pack then run | 8.020 | 45,541 | 23,834,016 |
| | Flat input | 6.808 | 34,610 | 18,169,538 |
| 513 segments, 19,444 values | Nested | 8.082 | 39,518 | 36,393,717 |
| | Pack then run | 7.881 | 37,656 | 26,473,901 |
| | Flat input | 7.355 | 36,713 | 21,291,951 |

`target/tmp/segmented-release.log` lines 5–7 (`obs-2b0`):
```text
test compare_segmented_with_nested_loops ... many-short nested: 4096 segments / 16380 values; 9.005 ms/run; 1.819 Mvalues/s; 62793 alloc/realloc calls; 29967552 requested bytes
many-short packed: 4096 segments / 16380 values; 8.020 ms/run; 2.043 Mvalues/s; 45541 alloc/realloc calls; 23834016 requested bytes
many-short flat: 4096 segments / 16380 values; 6.808 ms/run; 2.406 Mvalues/s; 34610 alloc/realloc calls; 18169538 requested bytes
```

`target/tmp/segmented-release.log` lines 8–10 (`obs-3is`):
```text
skewed nested: 513 segments / 19444 values; 8.082 ms/run; 2.406 Mvalues/s; 39518 alloc/realloc calls; 36393717 requested bytes
skewed packed: 513 segments / 19444 values; 7.881 ms/run; 2.467 Mvalues/s; 37656 alloc/realloc calls; 26473901 requested bytes
skewed flat: 513 segments / 19444 values; 7.355 ms/run; 2.644 Mvalues/s; 36713 alloc/realloc calls; 21291951 requested bytes
```

### 2. The reference loops agreed on outputs and the tested failures

The benchmark checks each result against independent Rust nested loops before timing (`obs-p3j`). The CLI failure tests put integer overflow before divide-by-zero, then reverse the order. Both scan and reduction match the nested Tessera loops' first failure class, operation and declaration span.

`target/tmp/test.log` lines 12–13 (`obs-3jp`):
```text
test segmented_repetitions_match_the_first_nested_failure ... ok
test segmented_offsets_reject_the_first_invalid_position ... ok
```

## Limits

The harness runs on one pinned core of a Ryzen Threadripper 9970X with Rust 1.100.1. It checks and warms each plan, then interleaves 21 timed calls per mode with counting disabled. A separate call counts allocator requests. The case has one timed run per build profile. The small release difference for skewed packing is a local result; in the unoptimized build, its median was 50.264 ms versus 48.034 ms for nested loops (`obs-2eq`).

Timing includes JSON input decoding and JSON-compatible result construction. It excludes linking and process startup. Flat input arrives prepacked; making that input is outside the measured run. These are full interpreter calls, so the measurement does not isolate kernels. Requested bytes include reallocations and do not measure peak memory or live bytes. The Rust loops check correctness; the performance baseline is nested Tessera loops. Neither native Tessera code nor GPU execution was measured.

## What would change this

Real workloads with different segment lengths or timing the kernels after decoding could change the ranking.

Reproduce from the repository root on Linux, substituting an available logical CPU for `8`:

```sh
mkdir -p target/tmp
export TMPDIR="$PWD/target/tmp" CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
taskset -c 8 cargo test --release --locked --offline -j2 --test segmented_benchmark \
  -- --ignored --nocapture --test-threads=1
```

---
Terms: *Packed* converts nested input inside the timed call. *Flat input* arrives as two arrays and validates offsets inside the call. An allocation call is an allocation or reallocation request.

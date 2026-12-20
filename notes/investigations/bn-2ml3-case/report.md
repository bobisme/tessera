# Do standalone CPU array probes preserve outcomes, and what do they cost on two local workloads?

**Final.** Case `case-vj6`, closed 2026-12-20. Answer `concl-1hw`, validated by a review in a separate session (`rev-2ya`).

## Summary

The two CPU fixtures kept their results and first failures in pre-integration revision `0d56b35`, compared with baseline `9e48874` (`obs-1jm`). In that comparison, the intervals for the compiled-out builds cross the 1% slowdown threshold (`obs-38z`).

- Tiny integer matmul: baseline 278.6 ns/call, compiled out 279.5 ns/call, recording 464.7 ns/call. The paired recording cost was +61.3% (`obs-3tq`).
- Fused attention: baseline 40,056.9 ns/call, compiled out 40,163.1 ns/call, recording 40,036.6 ns/call. The paired recording cost was +1.0% despite the ordering of the unpaired medians (`obs-3tq`).

**What to do:** Keep CPU array recording opt-in. Repeat on the integrated revision with controlled clock conditions and more shapes before claiming a 1% bound.

## Findings

### 1. The two CLI exports kept the fixture outcomes

The three CLI artifacts printed identical successful output and failed with the same diagnostics. A separate regression test calls the recording entry directly and compares both optimized and reference outcomes with the regular entry.

`target/tmp/array-observation-measurements.txt` line 7 (`obs-1jm`):
```text
matmul off: stdout SHA256 911839f8b33f, failing CLI 'Error: "line 2: matmul product overflow"', file 4557616 bytes
```
`target/tmp/array-observation-measurements.txt` line 15 (`obs-1jm`):
```text
attention off: stdout SHA256 1b2876325537, failing CLI 'Error: "expected 1536 elements, got 1"', file 4592064 bytes
```

### 2. The timed entry reported the path it took

The tiny matmul used the column path. Attention used one fused site. Neither fixture dropped records.

`target/tmp/array-observation-measurements.txt` line 9 (`obs-19d`):
```text
matmul observed: ColumnProduct Some(Layout) Int64 records=4 dropped=0
```
`target/tmp/array-observation-measurements.txt` line 17 (`obs-19d`):
```text
attention observed: FusedAttention None Float64 records=5 dropped=0
```

### 3. The cost of recording was larger on the tiny fixture

The test used 30 randomized three-way batches after five warmup batches on one pinned Ryzen Threadripper 9970X CPU. It bootstrapped median ratios of matched batches. The compiled-out CLI source contained no timing or recorder code.

`target/tmp/array-observation-measurements.txt` line 11 (`obs-38z`):
```text
matmul off/before: 1.0070 (paired 95% interval 0.9885 to 1.0199)
```
`target/tmp/array-observation-measurements.txt` line 19 (`obs-38z`):
```text
attention off/before: 0.9987 (paired 95% interval 0.9816 to 1.0187)
```
`target/tmp/array-observation-measurements.txt` line 12 (`obs-3tq`):
```text
matmul on/off: 1.6133 (paired 95% interval 1.5719 to 1.7250)
```
`target/tmp/array-observation-measurements.txt` line 20 (`obs-3tq`):
```text
attention on/off: 1.0100 (paired 95% interval 1.0009 to 1.0321)
```

## Limits

The batched calls include rendering. This one host used the `powersave` governor. The experiment did not measure p99, startup, peak memory, the full corpus or device timings. The CLI parity smoke test does not call the recording entry. The timings apply to the pre-integration implementation only; they do not estimate the costs of typed failure handling, call reuse or runtime guard recording on the integrated revision.

The reviewer noted that this covers two local shapes on a single shared machine and asked to recheck parity after typed failure integration. The integrated regression tests check parity separately from these timing results.

The case retains the raw batch times and bring-up output (`src-3ct`) and the measurement script (`src-huo`). The script uses standalone Rust exported before the change at revision `9e48874` as its baseline.

## What would change this

A different result or first failure on another fixture would narrow the parity claim. Repeated measurements whose intervals sit wholly above or below 1% would resolve the local compiled-out threshold for those workloads.

---
Terms: Compiled out means the normal generated Rust source has no recorder or timing code. Paired means comparing runs in the same randomized batch. First failure means the error returned before any later work can report another error.

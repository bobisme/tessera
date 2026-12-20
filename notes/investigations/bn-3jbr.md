# What CPU cost and loss does Tessera observation add?

**Final.** Case `case-33l`, closed 2026-12-20. Answers `concl-4wo`, validated by a review in a separate session (`rev-v69`); `concl-232`, validated by a review in a separate session (`rev-2x7`).

## Summary

No estimate for native probes or isolated counter overhead.

Detailed metadata cost 6.4–10.2 times the ordinary call time on the three tiny CPU inputs, before encoding and file I/O (`obs-3re`, `obs-3nd`). Whole-call sampling at 1% increased call time by about 8–19%. Both modes recorded every selected event at ordinary capacity. The paired disabled graph calls showed no slowdown above 1%. The frozen native comparison can exceed that threshold even when both executables are identical (`obs-3wb`, `obs-16c`, `obs-1cb`).

| Workload | Comparison | Result |
| --- | --- | --- |
| Three-integer sum | Ordinary to detailed, CPU 5 | 82 to 829 ns per call (`obs-3re`) |
| `day1` success | Ordinary to detailed, CPU 18 | 279 to 1,856 ns per call (`obs-3nd`) |
| `day1` failure | Ordinary to sampled, CPU 18 | 264 to 289 ns per call (`obs-3nd`) |
| Frozen `sparse_pair_energy` | Historical to current, CPU 18 | 131 to 137 ns per call, identical native bytes (`obs-1cb`, `obs-3wb`) |
| Unseen `sparse_pair_energy` | Historical to current, CPU 18 | 137 to 131 ns per call, identical native bytes (`obs-1cb`, `obs-3wb`) |
| `day1` failure, fresh CLI process | Ordinary to traced, CPU 4 | 1.14 to 3.77 ms wall time; 6,304 to 7,344 KiB peak RSS (`obs-yrc`) |

**What to do:** Keep capture opt-in. Repeat the [paired measurements](../../performance/observation/README.md) on isolated hardware before using a one-percent release gate.

## Findings

### 1. The native timing difference has no generated code change

The full native workers had identical hashes. The worst frozen case on CPU 18 also exceeded the 1% threshold on CPU 5. That is a timing deviation in the experiment; the generated instructions did not change. Ordinary checked graph calls showed no repeatable slowdown on these fixtures. The disabled CLI created no trace files, opened no sockets and linked no CUDA, database or telemetry libraries.

`CPU 5 build hashes and provenance / cpu5/host.txt` line 175 (`obs-3wb`):
```text
baseline/native: e1cb3098a93e9fb0d40376a7791fb753d196ba216f8e5d3ddcabea75fca10411 4962368 bytes
```

`CPU 5 build hashes and provenance / cpu5/host.txt` line 184 (`obs-3wb`):
```text
current/native: e1cb3098a93e9fb0d40376a7791fb753d196ba216f8e5d3ddcabea75fca10411 4962368 bytes
```

### 2. All-call metadata adds cost before publication

Recording each call increased time in all three graph workloads. The zero-capacity test dropped all events and preserved the first application outcome. The CLI refused to replace an existing FIFO. Truncation required salvage; the reader then reported an incomplete recording and unknown loss.

`CPU 5 paired intervals / cpu5/intervals.tsv` line 13 (`obs-3re`):
```text
graph	sum	ok	current/off	off	current/observe	detail	81.903812	828.602649	10.118926	9.957385	10.426985	70832	141664	0
```

`CLI wall time and peak RSS intervals / cli/startup-intervals.tsv` line 3 (`obs-yrc`):
```text
error	trace	1142587.0	6304.0	3765679.5	7344.0	3285.0	3.027540	2.776524	3.314965	1.163071	1.154916	1.168742
```

## What else we considered

- **Open:** Host scheduling, CPU frequency or process address placement could explain timing differences between identical native executables (`hyp-2c9`). Two pinned runs did not distinguish those causes.
- **Open:** Inventory construction may dominate capture on a tiny graph (`hyp-3e8`). These measurements combine inventory construction, event work and teardown.

## Limits

Shared-host timing is not precise enough to certify a one-percent native threshold; no whole-program instruction equivalence claim. The instruction and syscall checks cover the measured build and fixtures. The current recorder does not cover generated kernels; only their disabled paths were compared. Counters select reference execution, so their measured ratio does not isolate counter overhead. The study does not establish a file I/O percentile gate, replay correctness, or flight-ring and stalled-filesystem behavior.

## What would change this

A current-code control with probe work removed and isolated CPU cores would narrow the interpreter comparison. Timing inventory creation and event work separately would locate the enabled cost. A reference-mode baseline would let us measure counter cost without a dispatch change.

---
Terms: RSS is resident memory. A pair compares two batches in close succession. A native worker calls generated Rust kernels. A graph worker calls the checked interpreter. Salvage reads an incomplete trace without claiming that it is complete.

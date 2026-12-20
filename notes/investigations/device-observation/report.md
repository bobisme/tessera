# What does opt-in device observation cost for resident XOR training on the existing desktop GPU?

**Final.** Case `case-26l`, closed 2026-12-20. Answer `concl-3ss`, validated by a review in a separate session (`rev-1p7`). Full case: `exports/final/index.html`.

## Summary

In one bounded resident XOR training run, median paired throughput was
11.0% lower with metadata observation, 14.3% lower with scalar readback,
and 17.3% lower with tensor summary than with observation off (`obs-35r`).
The RTX 3090 also drove the desktop; this run does not isolate observation
cost from concurrent load.

| Policy | Median wall µs per four steps | Paired throughput relative to off (median; range) | Median device batch µs |
|---|---:|---:|---:|
| Off | 126.365 | 1.000 | Unavailable |
| Metadata | 140.842 | 0.890; 0.851–0.959 | 114.416 |
| Scalar | 145.133 | 0.857; 0.831–0.947 | 114.080 |
| Tensor | 148.713 | 0.827; 0.623–0.928 | 115.632 |

**What to do:** Keep observation opt-in. Use metadata when only execution
paths and traffic matter. If these overheads inform a default or a budget,
first repeat under controlled background load.

## Findings

### 1. Wall throughput was lower in every measured block with observation enabled

Each block started four processes from the same example, with modes in
rotated order. Each process warmed up for five batches and measured
eight more. Each batch contained four steps. The benchmark used the
generated `cuda-tree` executable with graph replay required. It measured
wall time from sending each step command through reading its reply,
including the local command and diagnostics path. It obtained all 40
device batch durations per enabled mode. Off had no device timer.

`notes/investigations/device-observation/resident-xor.txt` line 2 (`obs-2nq`):
```text
NVIDIA GeForce RTX 3090, 620.85.02, 3466 MiB, 0 %, Enabled
```

`notes/investigations/device-observation/resident-xor.txt` lines 27–30 (`obs-35r`):
```text
off: median_batch_us=126.365 median_paired_throughput_ratio=1.000 ratio_range=1.000..1.000 median_device_us=unavailable device_intervals=0/40
metadata: median_batch_us=140.842 median_paired_throughput_ratio=0.890 ratio_range=0.851..0.959 median_device_us=114.416 device_intervals=40/40
scalar: median_batch_us=145.133 median_paired_throughput_ratio=0.857 ratio_range=0.831..0.947 median_device_us=114.08 device_intervals=40/40
tensor: median_batch_us=148.713 median_paired_throughput_ratio=0.827 ratio_range=0.623..0.928 median_device_us=115.632 device_intervals=40/40
```

### 2. Requested summaries copied extra bytes outside application traffic

Every process ended at the same loss. Over the 32 measured steps of
each observed process, the 10-launch training template was replayed 32
times, with 96 additional direct launches. The application copied 768
bytes within the device and 32 status bytes from device to host.
Metadata did no summary reads. Scalar copied 8 bytes per batch and
tensor copied and scanned 72 bytes per batch. Each added one blocking
read per batch. See `obs-2lk` and the [raw rows](resident-xor.txt).

## What else we considered

- **Open:** Desktop or host scheduling could contribute to the differences
  (`hyp-uax`). The desktop stayed active and the run logged utilization
  only before and after it.
- **Open for the off comparison:** The application might submit different work
  under observation (`hyp-2pa`). The three observed modes agree on
  application traffic (`obs-2lk`). Off records no traffic; matching loss
  alone cannot establish an independently counted baseline.

## Limits

As `rev-1p7` notes: “One small resident XOR graph, shared desktop GPU and
five rotated blocks; metadata throughput loss is material on this workload.”
The five blocks give a descriptive range. They do not establish general overhead,
confidence bounds, or a stable ranking between summary modes. The run
does not separate event recording, host accounting, stderr output and
desktop interference. The batch durations have no shared absolute epoch,
so they do not measure overlap.

## What would change this

Repeat the same resident checkpoint and batch configuration under
independently measured load, separating host accounting, event recording
and diagnostics. The [benchmark harness](../../../performance/gpu/device_observation.py)
takes a generated `cuda-tree` build of `examples/gpu-mlp.tes` and uses
the checked-in XOR input.

---
Terms: A **resident** session keeps arrays on the GPU between commands.
A **template** is the captured sequence of kernels. A **replay** submits
that sequence once. A **blocking read** waits for the requested copy to finish.

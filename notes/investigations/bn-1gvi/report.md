# Can the standalone ingestion report stream mixed revisions under 32 MiB?

**Final.** Case `case-7w8`, closed 2026-12-21. Answer `concl-1pn`, validated by a self-review in the same session (`rev-3vi`). Full case: [case/index.html](case/index.html).

## Summary

Yes on the measured Linux host. The native binary processed 43,017,151 event
bytes under a 32 MiB address-space cap and gave the expected report (`obs-nbf`).
Each result below is the median wall time and maximum peak RSS across five
fresh processes on one core, including startup.

| Workload | Streaming Python | Standalone Tessera | Evidence |
|---|---:|---:|---|
| Frozen, 1,500 rows | 44.7 ms / 20,428 KiB | 11.4 ms / 3,864 KiB | `obs-w1b` |
| Held-out seed 52711, 12,000 rows | 72.1 ms / 20,004 KiB | 81.6 ms / 3,864 KiB | `obs-307` |
| Wide held-out seed 52712, 12,000 rows | 118.4 ms / 20,020 KiB | 130.7 ms / 3,864 KiB | `obs-nbf` |

**What to do:** Keep the isolated deployment and address-space tests as release gates.

## Findings

### 1. The report reads a file larger than its address-space cap

The driver checks output against an oracle based on values before serialization.
The wide case also checks that an eager whole-file read fails under the same
cap. The native binary keeps a bounded frame, a 64-event batch and a summary
with at most one entry per registry site.

`measurements.txt` line 6 (`obs-nbf`):
```text
single process per sample, warm filesystem, RLIMIT_AS=33554432, samples=5
```

`measurements.txt` line 13 (`obs-nbf`):
```text
held-out wide seed 52712: 12000 rows, 43017151 input bytes
```

### 2. The frozen run does not predict the held-out timings

The native binary uses less peak RSS across these runs. Its median wall time
is higher on both held-out workloads.

`measurements.txt` line 7 (`obs-w1b`):
```text
frozen: 1500 rows, 64500 input bytes
```

`measurements.txt` line 10 (`obs-307`):
```text
held-out seed 52711: 12000 rows, 664035 input bytes
```

## What else we considered

The hypothesis that native wall time is lower on every measured workload
(`hyp-5t6`) is ruled out by the short held-out run (`assess-tuh`, `obs-307`).

## Limits

The runs used a warm filesystem and one x86-64 Linux host. The benchmark does
not compare with optimized Rust. It uses a streaming Python reference with
an indexed lookup and direct accumulation; the interpreter is a separate
correctness reference in the deployment test. The timings do not establish
performance or address-space requirements on other hosts.

## What would change this

A rerun that fails the cap, changes a report, or consistently changes the
median ranking would change the corresponding finding.

To reproduce from the repository root, select an available CPU and use a
system Python build that can start under the same cap:

```sh
mkdir -p target/tmp
export TMPDIR="$PWD/target/tmp"
tessera build examples/ingestion-report.tes -o target/tmp/ingestion-report
taskset -c 24 /usr/bin/python3 performance/ingestion/report.py \
  measure target/tmp/ingestion-report --repeats 5 --seed 52711
```

The [raw measurements](measurements.txt) include the host, tool versions and samples.

---
Terms: RSS is resident set size, the physical memory resident at a point in time.
`RLIMIT_AS` is a Linux cap on a process's mapped virtual address space.

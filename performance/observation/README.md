# CPU observation costs (`bn-3jbr`)

On two pinned cores, detailed integer metadata took **6.4–10.2×** the
unobserved call time before encoding or file I/O. Sampling whole calls at 1%
added **7.6–19.2%** across these small workloads, with no unexpected loss.
The generated frozen kernels were byte-identical across builds. Their measured
ratios still sometimes exceeded 1.01, even on both cores for one frozen case.
These measurements do not support enabling capture automatically.

## Reproduce

From the repository root on Linux (Python 3, Cargo, Rust, GNU `time`,
`taskset`, `strace`, `nm`, `objdump`, `ldd`, and `size`):

```sh
mkdir -p target
export TMPDIR="$PWD/target" CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=3
export PYTHONDONTWRITEBYTECODE=1
taskset -c 6-7 python3 performance/observation/run.py --build-cpus 8-15 --cpu 5 --out target/observation/cpu5
taskset -c 6-7 python3 performance/observation/run.py --reuse-build --cpu 18 --out target/observation/cpu18
taskset -c 6-7 python3 performance/observation/checks.py --cpu 4 --out target/observation/cli
```

Adapt the CPU numbers to the host. Keep build and driver CPUs off the measured
core and its SMT sibling; wait for local builds to finish. The baseline is
`013f8d2f931e855d384d481655958e2a18844e45`, the unchanged parent of the first
interpreter probe commit. The measured current application source is
`8114b78`; the harness does not modify either build. Its direct Rust
compilation flags and all executable hashes and sizes are in `host.txt`.
Only reuse builds from the same checkout and configuration.

The machine was a Threadripper 9970X, rustc 1.100.1, AMD P-state
`powersave`/`balance_performance`. The two timed runs were sequential, pinned
to CPU 5 and CPU 18 in different L3 groups, with no simultaneous build from
this task. CPU 18's post-run snapshot shows other Rust builds on the host.
Both runs share a machine with background processes, stock boost and
unreserved SMT siblings. The manifests retain process snapshots, CPU
jiffies and affinity inputs; they do not establish exclusive residency or
hold frequency fixed.

Each case uses five warmups and 30 pairs of ≥2 ms batches. The seeded driver
shuffles cases each round and alternates order within each consecutive pair
of rounds. It checks values before timing, compares typed first errors, and
consumes outputs. Graph times include copying the input and formatting the
result fields. The empty harness measured 1.25–1.30 ns/call; no subtraction
was applied. The reported statistic is the median within-pair ratio of
per-call times. A percentile bootstrap resamples 30 whole pairs 4,000 times.
Intervals are per case, without a multiple-comparisons adjustment. They do
not account for systematic shared-host bias.

## Disabled comparison

The ordinary graph worker calls `Graph::run_with_failure` without inspect.
Historical-to-current median ratios for `sum`, successful `day1` and failing
`day1` were 0.954, 0.996 and 0.965 on CPU 5; 0.937, 0.984 and 0.958 on
CPU 18. These are release-to-release comparisons; they cannot attribute
improvements to observation.

| CPU | Inputs | Geometric mean | Worst median ratio (95% interval) | Cases with lower limit >1.01 |
| --- | --- | ---: | --- | ---: |
| 5 | Frozen | 1.0116 | `puzzle_checksum` 1.1142 (1.1122–1.1186) | 13/50 |
| 5 | Unseen | 1.0109 | `sparse_pair_energy` 1.0683 (1.0533–1.0712) | 12/50 |
| 18 | Frozen | 1.0003 | `sparse_pair_energy` 1.0451 (1.0430–1.0467) | 2/50 |
| 18 | Unseen | 1.0009 | `log_errors` 1.0690 (1.0495–1.1057) | 1/50 |

The inputs are the original 4,096-value prefixes and a disjoint 4,096-value
continuation (`8192..12288`) of the same frozen generator. This tests unseen
values, not a new distribution. Both revisions generated the same 50 Rust
modules, which matched the preserved handwritten Rust checks. The resulting
native workers had identical hashes and a 742,592-byte `size` text segment.
Even `sparse_pair_energy` (frozen), which exceeded 1.01 on both cores, cannot
be a generated-code regression between byte-identical binaries. Process
address placement, scheduling, cache and frequency are uncontrolled
candidates. The table retains the apparent losses rather than treating these
runs as precise enough to certify a 1% timing gate.

The disabled worker and native executables link no collector or encoder
symbols. The CLI has observation code for its opt-in path; both disabled
CLIs made the same sequence of entropy request sizes, created no files or
sockets, and wrote only the application output in the traced success fixture.
These checks clear CUDA-related loader variables and find no CUDA, database or
telemetry library link. The assembly captures `Graph::execute_checked`, where
the empty callback is inlined and the node loop does not call an observation
routine. The shared assembly still contains a reference-only operation-tag
and slot bounds check near the `take` boundary path. Rust must preserve a
potential index panic even when the callback is a no-op. This verifies no
collector call in the ordinary optimized loop; it does not establish that
all probe bookkeeping vanished from reference paths.

| Executable | Baseline `size` text | Current text | Current on-disk bytes |
| --- | ---: | ---: | ---: |
| Generated native worker | 742,592 | 742,592 | 4,962,368 |
| Off graph worker | 2,061,581 | 2,273,721 | 7,161,992 |
| Observation graph worker | — | 2,877,336 | 7,952,272 |
| Full CLI | 7,335,467 | 7,978,731 | 10,515,352 |

Historical size changes include unrelated work. The two current graph workers
use the same library; the 603,615-byte `size` text difference includes
collection, serialization, validation, and the harness for enabled modes.

## Enabled comparison

`detail` records optimized graph metadata for every call. `sample` is a
harness policy, not a shipped mode: it records calls 1, 101, 201, etc. within
each batch using the same recorder; it runs ordinary execution otherwise.
These calls include per-recording initialization, admission, attempts and
teardown in memory. They collect no timestamps or values. `counter` is the
shipped reference `Coverage` with preallocated counters. The tiny `sum`
checks equal outputs but the ordinary comparison uses optimized dispatch.
Its apparent gain is confounded by dispatch (including prefix planning) and
cannot establish the cost of counters alone.

| Workload/mode | CPU 5 off → on, ns/call | CPU 5 ratio (95%) | CPU 18 off → on, ns/call | CPU 18 ratio (95%) |
| --- | ---: | --- | ---: | --- |
| `sum` / counter | 81.8 → 68.9 | 0.847 (0.842–0.866) | 86.1 → 70.3 | 0.818 (0.802–0.844) |
| `sum` / sample | 80.0 → 95.2 | 1.192 (1.175–1.218) | 84.4 → 98.0 | 1.165 (1.128–1.192) |
| `sum` / detail | 81.9 → 828.6 | 10.119 (9.957–10.427) | 85.8 → 854.3 | 9.932 (9.758–10.126) |
| `day1` success / sample | 268.4 → 305.8 | 1.136 (1.121–1.141) | 279.8 → 316.7 | 1.138 (1.125–1.151) |
| `day1` success / detail | 268.6 → 1745.9 | 6.459 (6.410–6.551) | 279.1 → 1856.4 | 6.615 (6.559–6.750) |
| `day1` failure / sample | 255.5 → 274.9 | 1.076 (1.062–1.083) | 264.2 → 289.1 | 1.087 (1.077–1.096) |
| `day1` failure / detail | 255.1 → 1648.3 | 6.451 (6.408–6.488) | 265.5 → 1735.6 | 6.537 (6.412–6.590) |

The recorder retained 2, 8, and 4 events for the three graph inputs. No
sampled or detailed event was dropped. With capacity zero, loss was exactly
2, 8, and 4 per call, with no recorded events and the same application
outcomes. The checked error retains the first failed attempt and does not
report work that ran after it. The CLI refuses publication over a FIFO with
no reader, preserves stdout and the original error/status, and leaves the
FIFO intact. That exercises a refused destination, not a writer blocked in
the filesystem. Truncation is refused in strict mode; salvage reports
incomplete collection and unknown loss.

Median encoding time for an existing recording was 2.02–2.08 µs for
`sum`, 5.67–5.96 µs for successful `day1`, and 4.73–4.83 µs for failing
`day1`. Complete artifacts were **1,474**, **3,763**, and **3,285 bytes per
captured call** respectively. Off uses zero artifact bytes. With the 1%
harness rule the amortized serialized sizes would be approximately
14.7, 37.6, and 32.9 bytes/call if each selected run were written separately;
sampling timings exclude that drain. Fresh CLI wall time includes process
startup, parsing, execution and (with capture) serialization and synchronous
publication, along with the identical timing and affinity wrappers. For
successful `day1`, off-to-trace medians were **1.16 → 3.54 ms** and
**6,304 → 7,328 KiB** peak RSS. For the checked failure they were
**1.14 → 3.77 ms** and **6,304 → 7,344 KiB**. These are peak RSS values for
fresh processes, not measured recorder heap reservations.

## Data and remaining limits

- [CPU 5](results/cpu5/) and [CPU 18](results/cpu18/): `pairs.tsv.gz`
  records every timed pair, including both elapsed times, batch sizes and
  loss; `intervals.tsv` has every median ratio and interval; `drain.tsv`
  records separate in-memory encoding batches.
- [CLI evidence](results/cli/): paired startup and peak RSS, loss and
  dependency checks, syscall logs, hot-loop disassembly and symbol listings.
- The current CLI rejects tracing generated native kernels; enabled frozen
  ratios and the frozen counter gate are unmeasured. Reference coverage
  and optimized integer metadata are different paths.
- This CPU slice has no modeled file effects in the checked graph. No warm
  or cold 4 KiB file workload, application effect-order gate, or sampled I/O
  p99 is reported. Batch averages are not individual-call latencies.
- There is no flight-recorder ring or asynchronous sink here. The full
  bounded prefix buffer and occupied local path tested here do not establish
  ring-eviction or arbitrary stalled-filesystem behavior. CLI publication
  calls `sync_all`; its wall cost cannot stand in for an asynchronous drain.
  Replay, device instrumentation and parallel throughput were not measured.

## Paired ordered-provider I/O

[`effect-observation`](effects.rs) executes the same lowered scalar
`tryReadText` plan against a real Linux `DirectoryProvider`. It compares
capture off, every 100th call, every call, and every call with a stalled
consumer. The inputs are an existing 4 KiB file (warm page cache) and a
missing file (warm directory lookup). `NotFound` is a modeled result.
The harness checks both results and their attempt evidence before timing.
The [retry regression](../../tests/observed_effects.rs) separately checks
that attempted reads and the committed write occur in the same order with
capture off, enabled, stalled, and failed.

On a Linux host with regular-only `openat2` support, from the repository root:

```sh
mkdir -p target/tmp/effect-fixture
export TMPDIR="$PWD/target/tmp"
cargo build --offline --release --example effect-observation
taskset -c 18 target/release/examples/effect-observation \
  "$TMPDIR/effect-fixture" > "$TMPDIR/effects-pairs.tsv"
python3 performance/observation/effects_stats.py "$TMPDIR/effects-pairs.tsv"
```

Use an available CPU and a fixture directory containing no `missing` file.
The [raw pairs and summary](results/effects/) use five warmup pairs and
30 randomized-order pairs of 400 calls per workload and mode. Each p99
uses 12,000 individual calls per arm. The 95% intervals resample paired
batch ratios. Setup and in-memory drain are measured separately. The
stalled case never drains its 32-record queue; it models absent consumer
progress, without invoking a filesystem exporter. This comparison uses
the same binary for the disabled and enabled arms. It does not measure
cold storage, pre-instrumentation disabled cost, or external delivery.
The timings apply to the build in [host.txt](results/effects/host.txt);
the later integration with simulation faults and invariants was
revalidated for behavior, without replacing these timings.

See the [checked investigation report](../../notes/investigations/bn-2zgj.md)
for the measured results and limitations.

## Scheduler replay

Run `cargo run --offline --release --example scheduler-replay` on an idle
machine. To pin the process on Linux, build first with
`cargo build --offline --release --example scheduler-replay` and run
`taskset -c 12 target/release/examples/scheduler-replay` (choose an available
logical CPU). The program rotates four modes over the same two workloads.
It prints wall-clock nanoseconds per run, all sorted samples, and separate
loss counts. Timings exclude scheduler construction, transcript cloning
for replay, serialization and I/O. The ordinary trace measures this
workload's timer diagnostics; the dedicated transcript also records
scheduler and network boundaries.

See the [checked investigation](../../notes/investigations/bn-3lv5/report.md)
for the measured results and limits.

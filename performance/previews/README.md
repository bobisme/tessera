# Editor preview replay

[`session.json`](session.json) records two public editing sessions: a small
two-field calculation and a frequency ranking reached through a transitive
re-export. The second session's input is the integers 1 through 8,192 repeated
eight times, plus the listed suffix. The replay changes the entry, input,
transitive helper body and helper contract; it also deletes and restores a
dependency. The small session swaps which checked failure happens first while
both an overflow and a short prefix are possible.

From the repo root, with a release build and Python 3:

```sh
mkdir -p target/tmp
export TMPDIR="$PWD/target/tmp"
CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 cargo build --release --locked
taskset -c 18 python3 performance/previews/replay.py target/release/tessera --rounds 41
```

Use an allowed CPU on your machine or omit `taskset`. Each pair uses fresh
LSP processes and identical source paths. The runner alternates which mode
goes first, drops one warm-up round and compares exact ordered fields,
structured first failures (including locations), and missing-source errors.
It also checks explicit expected answers and runs stale-version and
stale-dependency probes. Edits and setup go through the real LSP; the baseline
executes the same optimized checked graph without retaining values.

[`cpu18.tsv`](cpu18.tsv) and [`cpu5.tsv`](cpu5.tsv) record measurements on two
logical CPUs of the same AMD Ryzen Threadripper 9970X host, with Rust 1.100.1.
Each file reports median microseconds per turn and retained
bytes after the turn. `setup_us` and `run_us` are server timings; `turn_us`
also includes edit notifications and diagnostics, JSON serialization, pipes
and client reply decoding. It excludes server launch/initialization, initial
fixture file creation and the extra stale probes. `retained_B` is a cache
estimate rather than peak RSS. Missing-source errors are compared but do not
produce a timing row because the server does not publish preview statistics
for an unresolved graph.

See the [checked investigation report](../../notes/investigations/bn-oj5g/report.md)
for results and limitations, and the [LSP method](../../verification/session.md#preview-the-current-buffer)
for request and response details.

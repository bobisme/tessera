# Snapshot-capable distribution passes the small-build gate

**Final.** Case `case-17f`, closed 2026-12-21. Answer `concl-27o`, validated by a self-review in the same session (`rev-frc`).

Keep the system linker and recheck after any launcher change. The
Cranelift build p95 stayed below 50 ms on all nine programs twice and
on all three scalar edits using BFD. The worst grid cell had only
3.241 ms of margin. The [previous package](bn-zml4-text.md) had lower
medians. Several components and host conditions changed between runs.

| Cranelift run | Highest p95, ms | Peak measured KiB |
|---|---:|---:|
| Nine sources (`obs-2gz`) | 46.759 | 20,788 |
| Repeat (`obs-6y9`) | 31.505 | 20,876 |
| Three BFD edit cases (`obs-35v`) | 33.291 | 20,236 |

Grid medians were 25.977–29.278 ms, including 21.060–23.007 ms for
link and publication. Separate first invocations also met budget.
LLVM reached 88,116 KiB and a 103.788 ms build median. The 50 ms
target applies only to Cranelift. All three mold edit cells exceeded
50 ms at p95, with relative MAD over 10%; the lazy branch reached
184.510 ms. Hold any linker switch pending more stable evidence.

## Reproduction

Use `b1896f3d` on the same [release host and toolchain](bn-3ixv.md#reproduction-and-limits),
CPU 6, GNU ld 2.47. Build the distribution compiler as linked there.
Use no trial environment overrides. From the repository root:

```sh
p=performance/native-ir/research
python3 -B "$p/release_grid.py" > target/grid.jsonl
python3 -B "$p/release_grid.py" target/grid.jsonl
python3 -B "$p/cli_builds.py" > target/edits.jsonl
python3 -B "$p/cli_builds.py" target/edits.jsonl
```

The two `grid-snapshot*.jsonl` archives contain 432 builds with
prebuilt runtime, fresh processes and destinations, and ordinary
execution without snapshot capture. `edits-snapshot.jsonl` contains
144 edited builds, with two result checks each. The grid uses system
`cc`; the edit harness explicitly selects BFD or mold. Terra verified
the quantiles independently. Nearest-rank p95 is the retained maximum.
Eleven measured samples per cell; filesystem cache uncontrolled.
No independent rerun. The system-linker grid records no linker identity.

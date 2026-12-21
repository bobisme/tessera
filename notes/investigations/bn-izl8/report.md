# What keeps the native persistent store build inside its 120-second gate?

**Final.** Case `case-15y`, closed 2026-12-21. Answer `concl-134`, validated by a self-review in the same session (`rev-60w`). Full case: [case export](exports/case/index.html).

## Summary

The native persistent store build fell from **114.90 to 29.51 seconds** (3.9× faster) on one x86-64 Linux host with rustc 1.100.1 (`obs-quo`). Both builds used the same `-O -C target-cpu=native` flags and 120-second cap. Deployment parity passed, and the store CPU build probe accepted the artifact (`obs-1pu`). The two earlier timeouts on `e1f06e76` were reported; the local baseline was `1cc81b10`.

**What to do:** Keep the existing 120-second probe and default optimization flags.

## Findings

### 1. Splitting large matches reduces Rust compiler work

The baseline emitted no match helpers. It left large matches in one Rust function because the plan was below the whole-plan size threshold and the check excluded all `Result` propagation. The patch also outlines matches of at least 256 steps in synchronous host programs when their propagation stays within the match. It leaves matches that need caller arguments or a lexical file handle in place.

`notes/investigations/bn-izl8/measurements.txt` line 5 (`obs-quo`):
```text
baseline elapsed=114.90 user=109.29 system=7.96 maxrss=7110228 exit=0
```

`notes/investigations/bn-izl8/measurements.txt` line 7 (`obs-quo`):
```text
final elapsed=29.51 user=31.24 system=1.04 maxrss=1631724 exit=0
```

The profiling runs compiled the captured Rust directly at the same optimization level. LLVM passes fell from 47.8 to 8.7 seconds and the walk that collects concrete generic instances fell from 17.1 to 4.4 seconds (`obs-1ab`). Stage times may overlap.

### 2. The store keeps its propagation targets and deployment behavior

The generated store has ten non-inlined helpers. All 39 `Result` propagation branches still target labels within the function that contains the branch.

`notes/investigations/bn-izl8/measurements.txt` line 9 (`obs-2gi`):
```text
final: outlined no-inline match helpers=10; Result propagation breaks=39; breaks without a local label=0
```

The CPU probe accepted the store with the existing cap. Deployment parity passed, including read and replace grants, error output, and file contents after the source tree was removed. The two test suites passed nine tests and left the isolated release test ignored (`obs-1pu`).

`notes/investigations/bn-izl8/measurements.txt` line 27 (`obs-1pu`):
```text
Capability matrix, store fixture: cpu_build.status = accepted; probe elapsed=30.29 exit=0.
```

### 3. Six control workloads emitted identical Rust

Pure JSON, whole-file and streaming word counts, the replicated register, cross-package statistics, and the concurrent-pair task fixture emitted byte-identical Rust (`obs-1nw`). The first candidate also changed pure JSON. Restricting the new rule to synchronous host programs restored the prior output for pure JSON without changing the generated store (`obs-2gi`, `obs-1nw`).

## What else we considered

- **Ruled out for these runs:** Dependency resolution or linking dominated the build (`hyp-1vp`). The store invoked rustc directly, and the linker took under 0.05 seconds in both profiles (`assess-oq6`, `obs-1ab`).
- Lowering optimization for the whole binary was unnecessary. The patch leaves the compiler flags in place and changes where the compiler can inline generated matches.

## Limits

The measurements used one active host and disk-backed `target/tmp`. The normal CLI comparison has one baseline and one final sample, with a second comparison from the compiler profiles. The ignored namespace release test and other hosts were not measured. Review limit: same-host self-review; no independent reviewer or deployed throughput measurement.

## What would change this

A store build over the cap with the outlined code, a deployment mismatch, or a compile failure from a match that requires a caller label would change the conclusion.

---
Terms: Outlining moves a generated region into a separate function. `Result` propagation exits the nearest matching result block early when an operation returns a modeled error.

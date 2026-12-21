# Scalar snapshots: buffer JSON and keep capture opt-in

**Final.** Case `case-1hb`, closed 2026-12-21. Answer `concl-1zu`, validated by a self-review in the same session (`rev-31g`).

Writing a 256-addition trace took about 1.2 ms with buffered output,
including startup and process exit. The earlier unbuffered run took
about 7.3 ms (`obs-2zm`, `obs-13o`). Separate runs; process timings include startup and file creation.
The comparison cannot isolate a precise speedup from buffering.

Median wall time in microseconds for the buffered launcher:

| Additions | Backend | Ordinary | Instrumented, off | Capture on |
|---:|---|---:|---:|---:|
| 1 | Cranelift | 278 | 282 | 307 |
| 1 | LLVM | 279 | 267 | 309 |
| 32 | Cranelift | 266 | 262 | 429 |
| 32 | LLVM | 273 | 265 | 425 |
| 256 | Cranelift | 296 | 288 | 1,198 |
| 256 | LLVM | 296 | 292 | 1,199 |

Disabled medians were within 5% of ordinary builds, with mixed paired
directions. Instrumentation still checks thread-local state. At 256
additions the executable grew by 126,976 bytes for Cranelift and
118,784 for LLVM. Capture wrote 127,199 bytes and peak RSS rose from
about 2,200 to 4,760 KiB. Use `--native-snapshots` only when inspection
is needed, then `--snapshot FILE` for each requested capture.

## Reproduction and limits

The [driver](../../performance/native-ir/research/snapshots.py) ran on
the Threadripper 9970X GNU/Linux host, CPU 6, rustc 1.100.1, clang 23,
at `3d25a0e7` with the scalar snapshot changes before closure integration.
Use the [release build](bn-3ixv.md#reproduction-and-limits), then:

```sh
p=performance/native-ir/research
python3 -B "$p/snapshots.py" > target/snapshots.txt
python3 -B "$p/snapshots.py" target/snapshots.txt
```

`snapshots-raw.txt` and `snapshots-buffered.txt` retain one warmup and
eleven rotated samples per cell. Both runs checked successful integer
chains against the interpreter, their addition results and consistency
of the snapshot across emitters. Failure and collision tests are separate.
Terra independently reproduced both summaries.
No independent rerun. Startup can hide disabled overhead.

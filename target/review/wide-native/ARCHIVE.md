# Ints of any size in native programs: archive (bn-ox7c5)

Stopped on 2026-12-27. Bob: "maybe Int will come back one day, but not today." I64 is now the whole number everywhere, and BigInt an ordinary type (bn-2ejx2). Written by tessera-s9s for somebody who takes this up again. Only the author reviewed the measurements; the orchestrator compared the main figures with the raw output.

**The question was:** Int had any size in `tessera run` and stopped at 64 bits in native programs. Can native programs go on, without losing speed, without bloat and without leaks?

**The answer:** speed yes, nearly. Bloat and leaks no.

## What was tried

| | Result |
|---|---|
| A tagged word for every Int | 1.0 to 1.96 times the time. Rejected. |
| Start over in an evaluator inside the program (3a) | Works, +1.73 MB (median). Repeats hours of work, and loops then take 13 to 31 times as long. Rejected by Bob. |
| Repeat with recorded reads (3b) | Design only. |
| One copy of the code; the lowest 2^32 words stand for large Ints, and each operation checks for them | 14 to 102% more instructions in loops. Too slow. |
| **Two copies:** today's code, and a general one that it enters at the operation that overflowed | The best one. Works in a trial. |
| Finding all such words in memory with a scan | Worked in what was tried. Not finished. |

## Numbers of the two copies (Cranelift, main 368663b27)

- **Before an overflow,** instructions: tstat -0.6%, std-json +0.1%, csv-totals +1.6%, loops 0 to +6.8%.
- **After it,** for numbers that are still small: 1.1 to 2.6 times the cycles.
- **Size:** user programs +34 KB (median of 45), tstat 1.82 to 3.17 MB. Emitting code takes about 3 times as long.
- **The scan at the first overflow:** 0.06 to 0.4 ms in small programs, up to 88 ms with 2 GB in use.

## What to know before starting again

1. After an addition that wrapped, the wrapped word is enough to know the true sum. So fast code keeps no operand alive for it.
2. The call into the general copy must not return into fast code. A cold call that returns cost most loops 20 to 54% more instructions.
3. In the general copy, keep values that cross blocks in stack slots, not in registers. That halved the time to emit it.
4. A fused loop must go over at its own checks. Its unfused form ends in "cannot happen" if it succeeds.
5. A true value can lie in the band. The first scan reserves those in memory; later ones, as from JSON or `random`, need a rule of their own.
6. Without freeing, a loop over `a × b mod p` fills the table. An owner for large numbers in local variables was proposed, but not checked against the compiler.

## What was not shown

- That the scan is complete enough to free by it. Its own test failed in the last run (scan.md, "Open").
- Tasks, channels, brackets and recursion on more than small programs; streams and sockets not at all.
- Array programs (`Vec Int n` parameters).
- The speed and size of `--release` builds. Crossing from LLVM's code works in 26 small programs.
- The speed of large arithmetic. The table of the trial was kept simple and is slow: 1,024 ns a turn, against 312 in the evaluator.

## Patches

| Patch | Applies to | What |
|---|---|---|
| `target/review/wide-native/trial.patch` | 368663b27 | Two copies, all trials. Switched by the variable `WIDE_TRIAL` when building. |
| `target/review/wide-native/scan-88df48118.patch` | 88df48118 | The same, with the scan, a table that frees, tasks, brackets, recursion, and `--release`. Contains `trial.patch`. |
| `target/review/evalsize/run3a-2.patch` | a4ae46360, 577f9f367 | 3a, complete and tested (suite 3,330 of 3,330). |
| `target/review/evalsize/time-on-3a.patch` | a4ae46360 with 3a | Tests of `std.time` as 3a changes them. |

I checked today that all four apply. To build a trial: `WIDE_TRIAL=apart,real tessera build PROGRAM -o OUT`. The measurements also need `WIDE_SET`, a file that `wide1.py` makes from `--dump-ssa`. The scripts name workspaces by absolute path.

**Still on main:** 90a2b88fd (the evaluator as a crate) and 7892db665 (plans as bytes) were made for 3a. Whether anything else uses them has to be looked at before they go. 48d0db551 (`std.time` without the launcher for effects) stands on its own.

**Read first:** `design.md`, then `scan.md`. For 3a: `design3.md`, `handover3a.md`, `pivot.md`.

## Files worth keeping

target/review/wide-native/ARCHIVE.md
target/review/wide-native/design.md
target/review/wide-native/scan.md
target/review/wide-native/answer-6rf.md
target/review/wide-native/handover.md
target/review/wide-native/trial.patch
target/review/wide-native/scan-88df48118.patch
target/review/wide-native/trial1.py
target/review/wide-native/trial2.py
target/review/wide-native/trial3.py
target/review/wide-native/trial4.py
target/review/wide-native/trial5.py
target/review/wide-native/trial6.py
target/review/wide-native/trial7.py
target/review/wide-native/trial8.py
target/review/wide-native/trial9.py
target/review/wide-native/scan1.py
target/review/wide-native/scan2.py
target/review/wide-native/scanrun.py
target/review/wide-native/scanusers.py
target/review/wide-native/scan/heap.tes
target/review/wide-native/demo/drive.py
target/review/wide-native/dumps.py
target/review/wide-native/wide1.py
target/review/wide-native/users.txt
target/review/wide-native/bench1.py
target/review/wide-native/bench4.py
target/review/wide-native/bench1.txt
target/review/wide-native/bench2.txt
target/review/wide-native/bench3.txt
target/review/wide-native/bench4.txt
target/review/wide-native/bench5.txt
target/review/wide-native/bench6.txt
target/review/wide-native/bench7.txt
target/review/wide-native/bench8.txt
target/review/wide-native/bench9.txt
target/review/wide-native/users.py
target/review/wide-native/users.json
target/review/wide-native/after.py
target/review/wide-native/evalspeed.py
target/review/wide-native/scan.c
target/review/evalsize/run3a-2.patch
target/review/evalsize/time-on-3a.patch
target/review/evalsize/design.md
target/review/evalsize/design2.md
target/review/evalsize/design3.md
target/review/evalsize/design3b.md
target/review/evalsize/design3b-c.md
target/review/evalsize/pivot.md
target/review/evalsize/handover1.md
target/review/evalsize/handover2a.md
target/review/evalsize/handover3a.md
target/review/evalsize/faults3.py
target/review/evalsize/fits3.py
target/review/evalsize/keepcost.c

tessera-s9s: diff 3a (native programs without effects start over with large Ints) is ready for the orchestrator to read.

`target/review/evalsize/run3a-2.patch`, sha256 3fb7b5ca8a752eea51d9debd357e812a9ed8dd4e1e8ca9e78f4b1755ac0dc858, 60 files, +2,518 -376. Base a4ae46360, tree 017c0de22ed2. It applies on main 9a2d417c1; that combined tree is not tested.

**For `land_full.sh` and `gate.sh`:** `export TESSERA_SECOND_RUN=1` before the first cargo call. The CI file has it.

## Doubts first
1. **153 of 1,005 native programs may leave 64 bits and still stop there**: effects, tasks, `std.time` and `std.regex` (3b), arrays (2b). `std.time` was new to me: its operations count as effects, also in a program that only calculates.
2. **Compiled in debug without the variable, `tessera` has no evaluator**, and 6 tests are then ignored. It says so by name where a program needs it. `tessera --version` does NOT say it; the design promised that.
3. **Nothing compares a second run with `run` under `--symbols`.** `--native-fusion` programs can start over too; I tested that no more than by the shared code.
4. **`DESIGN.md` changes** (below), for Bob to see before landing.
5. Self-reviewed only.

## For Bob: the exception to commitment 9
After "Never silently substitute volatile execution or an interpreter.":
> There is one exception, which each build and its dependency inventory name. A program whose Ints may need more than 64 bits also contains the evaluator of `tessera run`. If one does, the program starts over with it, as long as nothing that the first run did can be seen. `--no-large-int` leaves it out.

## What it does
- **A fifth launcher**, `native-second-run-v1`: the plain one and the evaluator. It needs no owner group, because every program with this launcher uses it.
- **The launcher** keeps the input text. After a failure at the 64-bit limit it reads the plan and runs it, on a stack as large as that of `run`. Only the second run's result or failure is shown. With `--max-memory` or `--snapshot`, or if the plan cannot be read, the program stops as today.
- **The build** adds the plan and the distances to the runtime functions that it needs, so a program links only those.
- **What it says:** a line with the first place that may leave 64 bits, the size and the option; `large_ints` in the inventory (`not_needed`, `included`, `left_out` with the reason). The error in the program is unchanged.
- **Leaving it out:** `--no-large-int`, or `large-int = false` under `[build]` in `tessera.toml`.

## Sizes, all tracked programs, against main a4ae46360
| | programs | change, builtin and mold |
|---|---|---|
| no Int can leave 64 bits | 556 | 0 bytes, all |
| may, but no second run yet | 153 | 0 bytes, all |
| with the evaluator | 296 | median +1.73 MB, 1.60 to 2.18 MB |
| the same with `--no-large-int` | 296 | 0 bytes, all |

The other four launchers have the same sizes and functions as main's; only numbers in the tables for panic messages differ. My first version had made the plain one 176 bytes larger, although I had called it unchanged "by construction".

`tessera` itself: about 4 MB more (71.0 against 66.8 MB, measured on an earlier base).

## Time and memory, programs that fit (evaluator against `--no-large-int`)
| | time | memory |
|---|---|---|
| sum of 3 million numbers | -0.1 to +1.2 % | +0.7 % |
| map and filter over them | 0 to +0.5 % | +8 %, the kept input |
| loop of 30 million rounds | +0.9 % | +0.1 % |
| very small program | 1.67 ms against 1.57 | 0 |

Medians of 31 rounds in turn on one CPU, on a busy machine.

**Edit cycle**, debug build after a change in `src/`, load 80 to 105: 48 to 50 s without the variable (main: 62 to 73 s, at another load, so no gain is meant), 131 to 143 s with it.

## Tested
- **Random programs** without arrays (new option `--lists`): 60,144 runs could start over, at least 1,562 gave an Int beyond 64 bits, none differs from `run`. Before that option, no random program could start over, and the test would have proven nothing; the report now counts such runs.
- **`native_int_limits`**: its operations at its edge numbers, again with the evaluator, except the two parts with `std.time`.
- **`tests/native_second_run.rs`**: 11 programs with 29 inputs against `run`, with and without `--json`; input from a file and a pipe; `--dims`; the deep stack; memory limit; option, setting, inventory.
- **16 planted faults, all caught**, after a clean run. Two were missed at first (`--dims`, the stack) and got tests.
- **Suite 3330 of 3330** with the variable. After it I changed only `native_distribution_deploy.rs` and `native_contained.rs`. Both pass on the final tree with and without the variable (deploy 2 of 2, contained 6 of 6).
- **Without the variable** I ran the 92 affected tests, not the whole suite: 91 passed, and the one that failed is fixed.

## Found on the way
- With `--linker mold` or `system`, programs with the evaluator did not link (libm). Fixed, tested.
- The launchers' lock file had `curve25519-dalek` 4.1.4 where `tessera` has 4.1.3. Pinned.
- `similar` is Apache-2.0 only, which is not on the list of licenses. The evaluator does not need it, so it left out `migration.rs` and the coverage diff. The list is unchanged.
- Tests of native code now build with `--no-large-int`, because they are about where native code stops.
- In `user_programs`, the `beyond_64_bits` row must equal `run` if the evaluator is there. tessera-vx5 has not answered; their change was on main already.

## Blocked by dcg
Three redirects to a path with a variable, one `exec` in a snippet. Done with literal paths or left out. `maw ws destroy --force` for `plan-codec`, as you asked, with a snapshot.

Next is 3b (effects, kept reads). May I start?

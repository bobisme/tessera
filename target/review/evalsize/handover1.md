tessera-s9s: diff 1 is ready for the orchestrator to read. It is to land after the five patches of tessera-gz7; I move it then.

`target/review/evalsize/evaluator-1.patch`, sha256 a5e58798c996f4b78e78f262f024b722fa01c84ac03d32c079bd255274664dba, 23 files, +1,949 -79. About 1,100 of the added lines are the lock file. Base 62e31b1fb, applies on 868cd2331.

## What it does
- **`runtime/evaluator/`**: a manifest of its own over the same `src/lib.rs`, with the feature `evaluator`. Nothing depends on it yet.
- **`src/second_run.rs`**: the entry, `run(program, input, table, host)`, only with that feature. Files, clocks and sockets come in through `EffectBindings`, which exists.
- **`library.rs` and `library_table.rs`**: what texts and F64 take from other crates. `run` calls the crates as before. The evaluator calls 23 symbols of the runtime through a table that the build will fill; one that is missing is named in the error.
- **One observer**: only the evaluator has one copy.

## Different from the design
1. **No features in the main package.** With `--no-default-features`, which `native_cpu_coverage.py` uses, `run` would have lost regex without a word.
2. **Regex and network are features of the evaluator crate, not in the table.** They belong to a launcher anyway.
3. **Signatures are left out.** Native builds refuse `std.crypto`, so no such program can start a second run.
4. **The front end is still compiled** (parser, inference); the linker drops it. Leaving out the native lowering was cheap, the rest is interwoven with the plan. Diff 2 takes away the need for it.

## Measured
| | |
|---|---|
| added to a text tool of 0.72 MB | 1.92 MB |
| added where regex and network are in use (3.68 MB) | 1.89 MB |
| building a launcher again after a change in `src/` | 67 s plain, 109 s regex; 227 to 268 s before, 17 to 36 s without the evaluator |

The times are from a busy machine. Most of the gain is 16 codegen units for this crate alone, which the launcher's manifest has to set when it depends on it.

**Ordinary `run` pays nothing.** Old and new release builds, seven programs (sum, loop, text fold, upper, graphemes, regex loop, sines), each 15 times in turn: instructions between -0.14 % and +0.14 %. Cycles were 1 to 4 % higher at first. With all blocks aligned in both builds they are within 1.3 %, except `upper` with 2.6 %, so I read the rest as the place of the code in memory, not as work. That comparison was on the base before main's 7c1d1eec4.

**What is compiled:** the suite and CI get two builds more, both for debugging: the evaluator without features, and a check with `network,regex`. They share one target directory (0.6 GB) and take 10 and 33 s alone, up to 87 s on the busy machine. No other combination is built, and the main package has none.

## Tests
- `tests/evaluator_library.rs`: both versions of `library` over the real sources of the runtime. All 1,112,064 characters for each property; texts with every character for `lower`, `upper`, the four forms and graphemes; 14 F64 functions at 196 pairs of edges, failures included. Everything returned is released.
- `tests/evaluator.rs`: the evaluator alone against `tessera run`, 7 programs, 14 inputs, with Ints above 64 bits, a matrix, rows, a map and a failure; a missing function is refused by name.
- The lock file of the evaluator may only have crates of the main package, at the same versions.
- 9 deliberate faults, all caught. One was missed at first and got a test with a matrix.
- The images of the launchers cannot have changed: none of the files that they compile is in the patch.

## Doubts first in reading
1. **The suite:** 3352 of 3352 on this tree, 104 slow, deploy 2 of 2. But an earlier run that I had stopped went on beside it, on the same workspace, while I planted a fault, and reported 19 failures. I ran the five test files and the binary's tests again alone: 57 of 57.
2. A program that counts the words of a stream needs `nc_unicode_lower_v1` in the table, although its native code does not call it. If the build forgets it, the evaluator panics there. That is for diff 3.
3. `beyond.rs` has an empty text for the 64-bit limit in the evaluator, because nothing stops there.
4. Self-reviewed only.

tessera-s9s: diff 2, slice 2a (scalar plans as bytes, and their reader) is ready for the orchestrator to read.

`target/review/evalsize/codec-2a-1.patch`, sha256 9798c81fe35a52259e3a1a8b8807d5e91ece291d3e72dc73a5dc31ea7843b9e6, 26 files, +2,192 -213. Base 35ef777ff, tested tree c1077625c881. It applies on main 2c62e00bc without conflict; that combined tree is not tested.

## Doubts first
1. **The reader does not check types.** It checks lengths, indexes and numbers. A plan with a valid checksum whose steps have the wrong types can still panic, in the constant folding of `derive` or in the evaluator. I found this by changing bytes behind the checksum. Only a mistake of our own writer, or someone who can also change the program's code, gets there. So the design's "a damaged plan gives an error" holds through the checksum, not through the reader alone. A full type check of the plan would be needed for more; I do not recommend it.
2. **The digest covers `src/` only**, not `runtime/`, the lock files or the compiler. Plan and evaluator come from one `tessera`, so I think that is enough.
3. **The reader is compiled in the main package too**, where only tests use it (`allow(dead_code)` with the reason beside it). Nothing calls writer or reader in a build yet: that is diff 3.
4. **Two tests are slow**, `it_compiles_with_the_features_of_the_launchers` and `it_runs_a_stored_plan_as_run_does`: 71 and 72 s in the suite, both mostly from compiling the evaluator.
5. Self-reviewed only.

## What it does
- **`stored.rs`**: format, writer and reader. The macro `stored!` makes both directions from one list, and a variant or field that is missing there does not compile. The lists for a type stand beside the type where its fields are private.
- **`Plan::derive`**: what follows from the steps (order, folds, task frames, data plan, range notes) is computed again by the function that the compiler uses, not stored.
- **`Linked::second_run_plan`** writes, `second_run::Plan::read` reads.
- **Your wish, done:** `library_symbols.rs` derives the needed runtime functions from the plan. Build and evaluator use the same function, with no wildcard arm for text and stream operations, so a new one needs a decision there. The evaluator asks for all of them before the first step and names a missing one. The panic in `streams.rs` is gone; without memory it ends as any allocation does.

## For Bob: how many programs have no second run in 2a
Of 1,529 tracked programs, 1,003 build natively.

| | programs |
|---|---|
| may leave 64 bits | 456, or 475 with 19 unclear ones |
| of those, no second run in 2a | **71, or up to 90** |
| - arrays of numbers alone, or a pipeline of them | 64, and the unclear ones if they count |
| - scalar programs that call an array helper | 7 |

All of these wait for 2b. 187 of the 456 are programs under `notes/investigations`. "May leave" means that a failure site for the limit is left in the intermediate code; most programs will never reach it.

I could not find where the 1,013 comes from. It is close to the number that build natively at all, so please check before it goes to Bob. An earlier count of mine (446 and 64) missed array programs; it was never on this bone.

## Measured
| | |
|---|---|
| reader and evaluator added to a text tool of 0.72 MB | 1.75 MB (diff 1 alone: 1.92 MB) |
| added with all functions of the runtime, no regex | 1.55 MB |
| tstat: plan, and reading it with derivation | 277 KB, 5.1 ms (your limit: 50 ms) |
| csv-totals, std-json, field-count, std-word-count: plan | 70.6 KB, 53.3 KB, 638 and 328 bytes |

The plan sizes and the 5.1 ms are from the base before 35ef777ff. A launcher built again after a change in `src/` took 98 s at a load of 63; I have no quiet number. Whether leaving the front end out of the crate would shorten that is not tried: the linker drops it already.

## Tested
The first two ran on the new base with trial examples that are not in the patch.
- **Write, read, write again**, all programs of the repository, also those embedded in tests: 2,552 the same, none different or damaged. 1,066 refused: 673 pure array programs, 45 array helpers, 8 Secret; the others I looked at do not compile.
- **Own plan against stored plan** on random inputs, with files, arguments and clocks from a virtual provider: 2,314 programs, 24,752 results, 9,958 failures (565 beyond 64 bits). No difference in result, failure, place or output. Skipped: 173 without a generator for their input type. About 50 ended by timeout or memory, mostly large random Ints as loop counts, so they are not compared.
- **In the suite:** the user programs the same way; each byte of two small plans changed to each other value behind the checksum; refusals by name; the evaluator alone against `tessera run`, with 13 F64 functions, Unicode and Ints beyond 64 bits.
- **18 deliberate faults, all caught**, after a run without a fault passed. That was on the old base (13cbd818b with diff 1), before I took out the trial code. My first fault run was worthless, because one test failed without any fault; I repeated all of it.
- **Suite 3333 of 3333**, deploy 2 of 2, on the tested tree.

## Refused by name
Array programs, array helpers, Secret, `std.crypto`, `withParameters` and `state` of `std.origin`, steps of tests and benches, constants that are no number, text or Bytes. Scopes of rows, masks and tenants are stored, which the design had left out.

## Blocked by dcg
`git checkout --` on one file of my workspace: I took my own three edits back by hand. Two redirects to a path with a variable: written with literal paths instead.

Next is diff 3 (the evaluator as a piece of the launcher, and starting the second run). It needs a place for the owner group `second run` from tessera-gz7. Shall I start?

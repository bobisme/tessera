tessera-s9s: DESIGN, diff 2 (the plan and its reader). For the orchestrator; nothing is built. Sizes are from an encoder for measuring on main 868cd2331, which gives an upper limit for the types. Self-reviewed only.

**What is stored.** Per function: types of the slots, steps, outputs and the layout of the result. Not stored: everything that is computed from the steps (order, folding, data plans, task frames). The reader calls the same functions as the compiler for those, so they cannot disagree. Places are stored as the user sees them, already mapped to files and lines. So neither the source text nor the linker is needed, and with them the front end leaves the evaluator crate.

**Format.** Binary, one pass: numbers as varints, operands relative to their step, texts and types once in tables. A call site is stored once with its caller. That matters most: tstat has 26,197 steps, and the call paths written out at each step are 62 % of its plan.

| Bytes | plain, paths at each step | as designed | designed, gzip -9 |
|---|---|---|---|
| tstat | 1,514,882 | 444,113 | 112,048 |
| csv-totals | 332,191 | 132,515 | 28,001 |
| std-json | 246,645 | 99,093 | 29,107 |
| field-count (small text tool) | 2,575 | 1,570 | 626 |
| std-word-count | 426 | 123 | 120 |

I would not compress in the first version: it helps only large programs, and the 1.9 MB of the evaluator dominate everywhere. What is left of tstat is two thirds operations, because its helpers are expanded at each call. Storing equal bodies once would help there, but it is a change of the plan and not of the format.

**Version.** The plan and its evaluator always come from the same `tessera`, so there is no compatibility to keep and no version number to forget. The head holds a digest of the definitions of all stored types, which the macro below takes from their source. If it differs, the program stops with today's limit error.

**Writing and reading from one definition.** A macro over the stored enums and structs makes both directions, so a new variant cannot be written without being read. Leaving a field out has to be written down, with the function that computes it. No serde: its derived code is made for each format and type, and we need one format (size not measured).

**What it shares.** Nothing with durable frames: those are JSON, live longer than a build and hold values, not plans. Nothing with `src/observe`, which stores runs. With the launcher's metadata it could share texts and places later (bn-kkvt2 stores equal failure sites once); I would not start with that.

**The reader does not trust the bytes.** Every length, index and type number is checked, and there is no unsafe code. A damaged plan gives an error and never a wrong answer from a half-read one. Test: every byte of a small plan changed, and random cuts.

**Slices**
- **2a:** scalar programs with their functions, tasks and effects. That covers all text tools.
- **2b:** calls of array helpers, array programs and the vector pipeline. I would wait with it for bn-8kkh6 and bn-1xn3u, because both change just these types. Until then such a program says by name that it has no second run.

**Proof:** every program of the repository through writing and reading, then run from both plans on its known inputs and on random Ints beyond 64 bits; output, failure and place must be equal. The digest changes when a field is added. Sizes for the five programs above.

**Not known yet:** the size of the reader's code (my guess is 40 to 80 KB) and the time to compute the derived parts again for tstat; both get measured in 2a. If that time is above 50 ms, I bring it back.

**Questions:** (1) May 2b wait for bn-1xn3u? (2) No compression at first, agreed?

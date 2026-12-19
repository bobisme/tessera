# Spike 44: one-shot pilot

Each agent submits three independent tasks on signed i64 lists. Return a vector. Assume the stated preconditions. Prefer efficient solutions. No algorithm is prescribed.

1. Four lowest strictly positive readings, high to low, counting duplicates. At least four positive readings.
2. Five distinct least frequent keys, least frequent first. Earlier first occurrence wins every tie. At least five distinct keys.
3. Seven largest readings in ascending order, counting duplicates. At least seven readings.

Use only this file and GUIDE.md as reading material. Write one submission per task (`1`, `2`, `3` with the assigned extension) in your assigned directory. No compilation, test runs, revisions, commits, other agents or inspection of other submissions. Report when finished. The judge runs the first submission unchanged.

## Arms and scoring

One fresh agent per arm: Rust standard library `pub fn solve(xs:&[i64])->Vec<i64>` in `.rs`; ordinary Tessera pipeline in `.tes` without contracts; synthesis from behavioral clauses only in `.spec`. The latter must pass certified synthesis. Freeze Tessera at `6ecc5d5`. Draw a single seed after submission. Use 128 valid inputs per task including duplicates, extremes and ties. Score first-pass correctness against an independent oracle. Compare warm in-process execution including output formatting on the same 8192 readings, excluding parsing and compilation. Repeat certification with the same cache to measure reuse. Report elapsed agent time, tokens where available and submission size. No second attempts. This small pilot measures a supported subset, with no claim of statistical significance.

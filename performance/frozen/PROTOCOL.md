# Frozen trial v1

`cases.txt` is the complete roster in order: name, Tessera body, independent
Rust expression separated by tabs. Wrap each body in `report(x) ←` and turn
`; ` into newline plus two spaces. Both compute one observable result, including
the formatted record. Baselines assume valid bounded inputs. Do not change a
case, discard a slow row, or add compiler rules keyed on names, constants or
programs. Changes to this protocol require a new version.

Use 4096 i64s. Starting with unsigned 64-bit state 17, advance before each
element by `state = state * 6364136223846793005 + 1` modulo 2^64. Use the high
16 bits modulo 63 minus 31. For `sparse_` keep every 13th element starting at
zero, setting the others to zero. Images are row-major 64 by 64. `lagDiff k`
is later minus earlier, `windowSum k` uses all complete overlapping windows,
`rowSum k` uses complete rows, `scanSum` is inclusive. Ranks preserve
first occurrence among equal frequencies. `best` is descending, `low`
ascending. `energy` sums squares; `spread` sums ordered squared distances.

Score all 50. Report parse, export and correctness failures separately. Time
only matching native programs, against the handwritten Rust expressions in
the same optimized executable on one pinned core, target-cpu=native, warmed
inputs and black-boxed calls. Include allocation and formatting and exclude
compilation, text input, verification and process startup. Alternate order over
nine batches of at least 5 ms each. Score by ratio of medians ≤2.0, goal
40/50. Also report coverage and ratio among supported cases. External engines
are secondary comparisons. Validate direct execution on smaller inputs
against the same Rust expressions and compare generated outputs on the timed
inputs. Check integer algebra independently in Lean. No claim that the suite
models arbitrary applications, that handwritten code is globally optimal,
or that a successful identity check certifies the compiler.

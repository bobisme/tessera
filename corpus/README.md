# Spike 1 trial

Each row in [tasks.tsv](tasks.tsv) gives a task, two input/answer pairs and a mistake to try. Blank input is an empty vector. Tuples represent ordered fields (`most, least` or `mean, variance`); counts are first-seen `(key, count)` pairs. `!short` means strict take failed, `!empty` means the statistic is undefined, and `!shape` means unequal vector lengths. These are trial expectations, including for operations still to be implemented.

```sh
uv run --python 3.12 corpus/check.py
cargo test --test corpus
```

The Python check independently computes all 48 answers. [The Rust trial](../tests/corpus.rs) runs all 24 tasks in named syntax and repeats the first eight in glyph syntax. Keep the answers fixed across syntax changes.

## Diagnostic exercises

Try each edit in `examples/day1.tes`. Record the first useful clue, how many runs it took to find it, and whether inspecting the intermediate values helped.

| Edit | Expected clue |
| --- | --- |
| Spell `counts` as `count` in the second branch | Name and line of the missing binding |
| Delete `keysByCount(desc) →` | `take` received ordered counts instead of a vector |
| Change `take 3` to `take 7` on the sample | Six distinct keys, despite 21 input elements |
| Replace `desc` with `asc` | Valid program; compare the first ranking against `popular`. On all ties, even the wrong direction gives the same answer. |

For the numeric tasks, `center` subtracts the mean, `energy` sums squares, `add_prefix` adds the first two entries elementwise to the full input, and `dot_reverse` pairs each element with its mirror. Variance uses the population denominator. The trial deliberately distinguishes a scalar (broadcast) from a shorter vector (error).

## Spike 1 result

All 48 named cases and 16 compact cases passed. Replay the four edits with `cargo test --test corpus deliberate_edits -- --nocapture`. The first two failed during graph construction on lines 4 and 3. The third failed on execution at line 3 with the actual length 6. Each gave a useful clue on the first attempt. For the fourth, the all-ties case passed, then the sample produced `193050` twice. Inspection showed both `%2` and `%5` ranking ascending. Keep both an input with ties and one with unequal counts.

On this machine, 11 warm invocations with stdout discarded took a median 0.71 ms for `target/debug/tessera inspect examples/stats.tes examples/stats.txt` and 11.65 ms for `cargo test -q --test corpus` (range 11–42 ms). These include process startup, exclude recompilation and say nothing about proof latency. This was a scripted exercise; human diagnosis time remains unmeasured.

**Proceed to a narrow verification experiment.** Keep the shared graph and explicit parameter syntax. `mean(xs) ← sum(xs) ÷ length(xs)` works well for two reductions of the same input. For `xs + (xs → take 2)` parentheses are essential: removing them moves the take after addition and can hide a length error. Show grouping in inspection and include caller locations in failures before extending the shorthand. A failed `inspect` currently loses the partial trace. Defer extra glyphs and a general filter until another task demands them.

Start with one claim: replacing a stable ranking followed by strict take with bounded selection must preserve the ordered prefix and the short-input failure. Reuse the existing tie and short cases, then change the cutoff and measure which proof obligations survive. This trial establishes examples and a baseline for the edit loop; it provides no formal guarantee.

# Checks behind the second part of `notes/brainstorm.md`

Ten Python scripts. Each tests one mathematical claim that the brainstorm leans on, against a plain baseline, and prints what it found. They are experiments about the mathematics. None of them runs Tessera, and there is still no Tessera compiler or benchmark.

Run any of them from the repository root:

```sh
uv run --python 3.12 verification/04_seminaive.py
```

Each file declares its own dependencies (PEP 723), so `uv` fetches what it needs: `z3-solver` for 01, `numpy` for 06, 08 and 09, `tiktoken` and `tokenizers` for 07. Scripts 03, 04, 06, 07 and 08 read puzzle inputs and reference solutions from `../../aoc/2026` and `../../aoc-uiua/2026` (override with `AOC_DIR` and `AOC_UIUA_DIR`). Reference solutions are run as subprocesses with `-B`. Answers for real inputs are compared, never printed. Script 07 also calls the installed `uiua` binary, downloads tokenizer vocabularies on first run, and skips what it cannot reach.

Random seeds are fixed, so counts repeat exactly. Timings are from one 64-core Linux desktop and will differ elsewhere.

| Script | Claim | Result | Evidence |
| --- | --- | --- | --- |
| `01_laws_from_enumeration.py` | Law tables can be mined: enumerate short pipelines over 17 primitives, compare outputs, keep the laws that do not follow from smaller ones. | 2,209 typed pipelines of length ≤ 3 have 879 behaviors. 145 independent laws generate all 1,330 equalities. 107 of them fall under 13 named rules. With `--len 4`: 23,897 pipelines, 5,455 behaviors, 397 candidate laws, of which **8 are false** and are refuted by fresh inputs. | Sampled, then re-sampled on 4,000 fresh inputs |
| | Equality of rearrangement pipelines is decidable by index arithmetic. | Z3 proves all 309 equalities the samples suggest in that fragment (2,467 at length 4), separates 300 of 300 unequal pairs, and refutes `↓1 → ⧻ → +1 ≡ ⧻` on the empty array. | Proved for every length |
| `02_orbit_testing.py` | A function that only compares elements for equality is fixed by its values on one input per equality pattern. | Bounded selection agrees with the stable-sort reference on all 142,418 patterns of length ≤ 10. Reversing the ascending ranking fails on the 4th pattern. Smallest product counterexample: `[2 3 5 7]`, 30 against 105. | Exhaustive up to the bound, for every element type |
| | The reduction is unsound for a plan with a stronger type. | A plan that breaks ties by value passes all 142,418 tests and is wrong. It fails the injective-relabelling law and is caught by the 5th weak order. | Counterexample |
| | `longest_is_maximal` and `wheel_bounds` from the brainstorm. | Hold on all 2,015,538 color sequences of length 1–8. The bound is attained for all 3,002 multisets. | Exhaustive up to the bound |
| `03_backward_sets.py` | Day 8: a slice far into a self-referential sequence needs few backward steps. | Tracing agrees with materializing on 420,000 positions. A 1,000,000-character slice at offset 10¹⁴ shrinks to 5 seed positions in 7 rounds. Position 10¹⁰⁰⁰ needs 13 hops. Real input matches the reference. | Sampled; reference match |
| | Day 11: the set of inputs that reach a target is the preimage of a point, computed with interval sets. | Example: 40 inputs in 19 intervals. 2,000 random programs agree with brute force. Real input matches, and the exact answer needs **122,880 intervals**. | Sampled; reference match |
| `04_seminaive.py` | Day 5: the frontier optimization is the derivative of a union-linear step. | Real input: 79,407 button presses instead of 513,333 (6.5× fewer), same fixed point, matches the reference. A bilinear step needs the bilinear rule: the linear rule returns 354 of 385 elements. | Sampled; reference match |
| `05_closure_semirings.py` | One elimination routine computes the closure `A*` over any closed semiring. | The same code matches Bellman–Ford and graph search on 600 graphs, exhaustive widest-path search on 200, and Gauss–Jordan on 15,131 rational systems. **3,363 solvable rational systems (18.2%) hit a zero pivot**, because a semiring has no row exchange. Eliminating interior vertices leaves boundary distances unchanged on 400 graphs. | Sampled |
| `06_fredholm_certificates.py` | Day 7: each of the three outcomes has a short witness that a checker of under 30 lines can verify without elimination. | 20,000 random systems: witness kind, independent rank computation and checker verdict agree. 20,000 of 20,000 corrupted witnesses are rejected. Real input (800 equations, 911 points): exact elimination 87 ms, check 3.4 ms, and the witness names 144 lines that fix SHOVEL. A float solver rounded to rationals passes the same checker, but is slower here (0.3 to 2 s across runs). | Sampled; every real answer certified |
| `07_tokens.py` | Glyph count is a poor proxy for model cost. | Under `o200k_base`, the 40 candidate glyphs cost 1.88 tokens each on average (9 cost three). Days 1–8 in Uiua: 2,219 tokens as glyphs, 1,594 as English names, 1,654 with one token per glyph, 4,409 for the Python references. Characters differ by 5.4×, tokens by 2.0×, DEFLATE bytes by 2.1×. 22% of the Uiua tokens only parse input. | Measured; the name view formats back to the glyph source for 8 of 8 files |
| `08_squares_plans.py` | Day 3 has a second good plan, and density picks the winner. | Three implementations agree on the published examples, on 400 random grids and on the closed form N²(N²−1)/12. On 141×141 grids the crossover is between 8% and 10% density. Fully dense: 18 ms against 2,243 ms. **The real input (6.5%) is on the sparse side: 8.3 ms against 18.2 ms.** | Sampled; reference match; timings |
| `09_lawful_numbers.py` | A float left fold is order-dependent; a correctly rounded sum is a lawful monoid if chunks exchange exact partials. | 985 different results over 1,000 orders against 1. Exact merging matches on 3,000 of 3,000 chunkings; rounding before merging breaks 2,541. Cost on 750,000 floats: 27.6 ms against 0.10 ms for a SIMD pairwise sum. | Sampled; timings |
| | Wrapping arithmetic is harmless exactly for ring expressions. | `+ - ×`: 20,000 of 20,000 correct mod 2⁶⁴. Add `min`, `<` or `÷` and 892 to 2,507 results that fit at the end come out wrong. | Sampled |
| | Variance is one reduction, and the carrier matters. | `(n, Σx, Σx²)` is exact over ℚ and returns −40 in floats for data near 10⁸ whose true variance is 0.085. `(n, mean, M2)` is right to nine digits there. | Sampled |
| `10_assumption_labels.py` | Label each plan with the minimal assumption sets it needs; one saturation then answers every contract. | Labels agree with a fresh restricted saturation for 16 of 16 subsets, on three sources. Two obligations can be worth nothing alone and 22.9× together. | Exhaustive over subsets, on a toy rule set |

## Reproducing the numbers quoted in the brainstorm

```sh
uv run --python 3.12 verification/01_laws_from_enumeration.py           # add --all for every law, --len 4 for longer pipelines
uv run --python 3.12 verification/02_orbit_testing.py --oeis            # --oeis asks oeis.org to name the two count sequences
uv run --python 3.12 verification/03_backward_sets.py
uv run --python 3.12 verification/04_seminaive.py
uv run --python 3.12 verification/05_closure_semirings.py
uv run --python 3.12 verification/06_fredholm_certificates.py
uv run --python 3.12 verification/07_tokens.py
uv run --python 3.12 verification/08_squares_plans.py
uv run --python 3.12 verification/09_lawful_numbers.py
uv run --python 3.12 verification/10_assumption_labels.py
```

The whole set runs in under a minute.

## What these checks do not show

- Nothing about Tessera's speed. Both day 3 plans are NumPy and Python big-integer code, so the crossover density is specific to those constant factors.
- Nothing about model behavior. Script 07 counts tokens. No model was asked to write or repair anything.
- Days 9, 10 and 12 are not reimplemented. The brainstorm's remarks about them are untested.
- The law miner works on one-argument pipelines over integer arrays. Binary operations, rank and floats are out of scope.
- The parsing share in script 07 rests on a hand classification of lines, listed in the script.

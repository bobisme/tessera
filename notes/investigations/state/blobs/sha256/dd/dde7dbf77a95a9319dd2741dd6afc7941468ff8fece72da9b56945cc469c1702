# Protocol, frozen before the search was written

Question: can Tessera find a partition and its prefix statistics from pair
cost values alone, without the hinge basis or reflected sweep of bn-92gw?

The search may call `cost(x, y)`. It never receives the expression. Lean
receives the expression and must prove the found law equal to it.

Allowed grammar: cuts `y < a*x + b` with integer a, b; integer polynomials
inside a piece; sums over sorted prefixes. Degrees, coefficients, number of
pieces, cuts and statistics must be found. This grammar was chosen with the
absolute distance example in mind, and the same author chose cases.tsv.

* `solve`: a law is returned and Lean accepts it.
* `abstain`: no law is returned.
* `reject`: a law may be returned, and Lean must refuse it.

Also required:
1. Move one cut of a found law. Lean must refuse the change if it alters any value.
2. Random costs: seeds 0..99 from a generator committed with the search,
   run once and reported whole. Every returned law goes to Lean. An
   accepted law that disagrees with enumeration is a soundness failure.
3. Compare per-element output with direct enumeration.
4. Report observations, search time and Lean time. Compare with the
   template on absolute distance, and run time with direct enumeration.

Stop if absolute distance only succeeds by adding a distance-specific term.
Keep failed cases in the results, including any that contradict `expect`.

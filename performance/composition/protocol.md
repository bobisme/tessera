# Two-book crossover

Use [book A](../laws/book.json) and train B on the first six [previously scored structural programs](../structure/first.txt) with the same cold discovery and Lean gate. Freeze both before drawing one seed. Draw eight distinct signed pairs per training set. Apply monomial weights to A, whose degrees leave room for them. Retain any cancellations or coincidences. Append the six earlier mixed-degree cases as controls. This is a controlled composition test of known components, not a blind draw from an independent distribution.

Run both books with and without the two-template search, plus the untrained homogeneous-first method, on every case at budgets 16 and 64. Use the [earlier judge](../laws/protocol.md) and CPU 8. Count mismatched formulas and failed proofs against the arm even if it could have found another answer. Report results by source group and book; include the one-time index construction separately. No retuning or retries.

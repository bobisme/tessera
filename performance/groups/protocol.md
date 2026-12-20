# Unlabelled factor discovery

Freeze the implementation, [judge](../../examples/factor_trial.rs), [generator](draw.py) and this protocol before one 64-bit seed. Use the previous [factor trial](../factors/protocol.md) gates, budgets, CPU and timing. Six expanded inputs per middle coefficient −2, 3, 1 and 5, in that order. Two different positive degree-four residual monomials replace the previous single one. Preserve all draws, duplicates, failures and overlaps.

Pool both two-entry factor books with the six-entry original law book and six-entry composition book B. Sort the 16 normalized shapes by serialized value. No group labels enter mining. Compare:

* `AB`: previously hand-grouped factors in A then B order. `unit`: full polynomial solver.
* `base`: mine the pooled 16. `control`: add previously verified mixed cases 1 and 7 from the factor trial. `added`: instead add cases 13 and 14 from that trial, both from the previously missed third family.
* `first`: only the highest-ranked suggestion from `added`. `fallback`: all `added` suggestions followed by the full polynomial solver.

Mine symmetric pairwise polynomial GCDs, count distinct supporting laws, order by `(support − 1) × floor(degree/2)` then support descending, then coefficient vector ascending. Skip degrees above six. All searches share observations within an attempt. Group ordering uses no target data. Report success per family and budget, observations and median search time, including overhead on misses. The fourth family is absent from all training. These are generated families with known degree bounds, not a blind exam.

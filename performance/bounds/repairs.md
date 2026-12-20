# How much would one bound have to change?

The [conflicting schedule](conflicts.md) starts at 10, finishes at 15 and allows at most four minutes total. With those inputs fixed, the [example](../../examples/repairs.rs) finds three alternatives:

| Original rule | Relaxation | One feasible schedule |
|---|---|---|
| 0: start exactly at 10 | Allow starting up to one minute later | `[11, 14, 15]` |
| 3: duration at most four | Raise the maximum to five | `[10, 13, 15]` |
| 4: finish exactly at 15 | Allow finishing up to one minute earlier | `[10, 13, 14]` |

Each row stands alone. If both timestamps are mandatory, only the duration change is relevant. The API leaves the original plan unchanged. The caller decides which requirements may be relaxed.

```sh
set -o pipefail
cargo run -q --example repairs | mise x lean@4.36.0 -- lean -DwarningAsError=true --stdin
```

The example prints alternatives to stderr and sends the duration proof to Lean.

## Why the search is complete for one change

`Conflict::repairs` first checks the supplied contradiction. Every successful single edit must relax a side cited in that contradiction: changing any other side leaves the same proof of impossibility intact. This also works with a conflict that hasn't been reduced. Inputs and signed 64-bit domain limits stay fixed.

For each candidate, the [solver](../../src/bounds/conflict/repair.rs) temporarily removes just that directed inequality, keeping the opposite side and every other rule. If a negative cycle survives, that edit alone cannot work. Otherwise, for a removed edge `u → v` of weight `w`, the shortest path from `v` back to `u` gives a return cost `d`. A feasible change must satisfy `w + change + d ≥ 0`. The shortest-path distances themselves give an assignment attaining equality after translation to the constant zero vertex.

This checks the entire specification. For example, if `y ≤ 2` conflicts with both `y ≥ 3` and `y ≥ 8`, the first conflict suggests one unit. The required relaxation is six.

The iterator yields the smallest sufficient relaxation per repairable side, in rule order. An empty iterator means no single representable bound change suffices. A search error is reported separately. This API does not search for combinations of edits. With `n` outputs and `m` rules, each candidate costs O(n(n + m)) worst-case time. Streaming keeps working space linear unless the caller retains the results.

## Evidence

`Repair::verify` checks the witness against the edited rules and replays a contradiction with the relaxation reduced by one. Since relaxing a bound can only add solutions, that contradiction excludes every smaller integer change. The check needs no shortest-path search.

`Repair::lean` emits two obligations for the supplied inputs: the witness works, and any assignment satisfying the rules with this side adjusted needs at least the proposed change. Lean checks individual suggestions. The enumeration code, source translation and absence of alternatives remain outside those proofs.

[Tests](../../tests/bounds_repair.rs) compare suggestions with explicit edits across small specifications and cover overlapping conflicts, stale witnesses, extreme integers and deliberately overstated proof claims.

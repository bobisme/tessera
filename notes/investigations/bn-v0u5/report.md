# Do the tested shape, join and transition workloads justify dedicated parameter kinds?

**Final.** Case `case-8kr`, closed 2026-12-21. Answer `concl-323`, validated by a self-review in the same session (`rev-2ao`). Full case: `exports/case/index.html`.

## Summary

Keep the existing encodings for these three workloads. The compiler already
rejects conflicting inner extents (`obs-32t`), structurally distinct join keys
(`obs-2fj`), and committing a known committed value (`obs-fpa`). The tests
also show where these checks stop: a wrong key can still have the right type,
and an old open value can still be reused.

**What to do:** Use symbolic extents, explicit key domain labels, and phantom
state types here. The case's proposals (`dec-32w` and `dec-3up`) recommend
retaining these encodings. Neither proposal is a broader language decision.

## Findings

### 1. A shared extent checks the fixed-rank contraction

The runtime shape list and the symbolic matrix signature both compute
17 and 39 for the same two-row matrix and weights. The list validates the
descriptor and the data at run time. If the declared matrix inner axes are
2 and 3, `type` rejects the contraction and prints both shapes at `@`.

`target/tmp/parameter-kinds-cli.txt` lines 1–4 (`obs-32t`):
```text
list_ok (exit 0): ⟨result: Ok([17, 39])⟩
dense_ok (exit 0): ⟨result: [[17], [39]]⟩
list_bad (exit 1): entry returned Err("shape columns do not match weight length")
dense_bad (exit 1): shape-dense-mismatch.tes:line 2: matmul requires equal batch and inner dimensions: ["r", "2"] @ ["3", "1"]
```

### 2. Structural key labels can distinguish order and receipt IDs

The explicit join projects keys from concrete records. Selecting the receipt
field when both IDs are `Int` type checks and joins the payment to a different
order. Giving both sides an `order` key record preserves the intended match.
Selecting a `receipt` key record instead fails before execution. The
diagnostic names both types at `join.tes:line 6`, inside the helper.

`target/tmp/parameter-kinds-cli.txt` lines 5–7 (`obs-2vw`):
```text
join_ok (exit 0): ⟨result: [(1, "one", true), (1, "one", false)]⟩
join_primitive_bad (exit 1): join.tes:line 6: join expects the same key type, got Int and String
join_wrong_field (exit 0): ⟨result: [(2, "two", true)]⟩
```

`target/tmp/parameter-kinds-cli.txt` lines 8–9 (`obs-2fj`):
```text
join_structural_ok (exit 0): ⟨result: [(⟨order: 1⟩, "one", true)]⟩
join_structural_bad (exit 1): join.tes:line 6: join expects the same key type, got ⟨order: Int⟩ and ⟨receipt: Int⟩
```

### 3. Phantom states reject the wrong input type but do not consume a value

Both transaction models return ID 7 from an open input. The value variant
checks for a committed input at run time. The opaque variant moves that check
to the call site when the input type is `Transaction[Committed]`. A caller
can still retain and pass the original `Open` value twice. Preventing that
requires a consuming operation with ownership checks.

`target/tmp/parameter-kinds-cli.txt` lines 10–14 (`obs-fpa`):
```text
protocol_value_ok (exit 0): ⟨result: Ok(7)⟩
protocol_typed_ok (exit 0): ⟨result: 7⟩
protocol_value_bad (exit 1): entry returned Err("transaction already committed")
protocol_typed_bad (exit 1): protocol-state-mismatch.tes:line 3: expected Transaction[Open@transaction.tes]@transaction.tes, got Transaction[Committed@transaction.tes]@transaction.tes
protocol_reuse (exit 0): ⟨result: (7, 7)⟩
```

## What else we considered

We ruled out “Introduce dedicated shape-list, schema and protocol kinds”
(`opt-2h4`) for these examples. All three static negatives already fail with
the current encodings. The controlled failures give separate reasons to
check run-time shape data, label domains, and track ownership.

## How the answer changed

The conclusion's second version added a testable condition for reconsidering
the result. The earlier self-review (`rev-2bn`) supported the same recommendation.

## Limits

These examples do not exercise generic rank, schema evolution, or single-use
external resources. The join editor reports the expected messages but
attaches them to the entry file rather than the helper. The fixed-rank dense
example builds on native CPU; the positive shape-list, join, and protocol
fixtures use the CPU interpreter (`obs-1au`). We did not execute GPU code,
implement a competing kind system, or obtain an independent review.

## What would change this

Bring a runnable rank-generic composition, schema transformation, or protocol
relation that existing extents, types, and ownership cannot express. Include
a positive and a negative program to show what the proposed kind rule adds.

---
Terms: An extent is an axis length. A parameter kind classifies a type-level
argument. A phantom state is a type argument that does not occupy a field in
the transaction value.

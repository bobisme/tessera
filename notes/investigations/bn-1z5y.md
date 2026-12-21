# Structured first-failure oracle

**Draft.** Case `case-2rj`, paused. The oracle does not certify full trial parity.

## Summary

For one integer sum overflow the interpreter and production Rust agree on
structured class, operation, declaration span and logical index. Both trial
backends produce the same index but not structured metadata (`obs-n7r`).
For one malformed input, stock emits structured failure and the trial exits
2 without a diagnostic (`obs-2vr`). Eight controlled helper/effect cases
match between interpreter and stock CPU (`obs-otm`), but both trial builds
reject the fixture (`obs-s2g`). These examples are not a general result.

**What to do:** Retain production Rust as reference. Track structured
native status/origin against `bn-2nf4` in `bn-4fv4`, launcher input
diagnostics in `bn-1xnl`, helper origins in `bn-p9di` and effect ordering in
`bn-ify7`. Replay the currently unsupported trial cells when those land.

## Findings

The executable protocol is `tests/native_first_failure_oracle.py`. Its raw
input and output are in `notes/investigations/native-oracle-samples-v5.json`.
The empty sum and ordinary sum agree across interpreter, Rust, Cranelift and
LLVM. All four detect the selected overflow at logical index 1. In the stock
diagnostics the declaration line is 2, while the production human-readable
message says line 3 and the interpreter says line 2 (`obs-n7r`). The script
compares structured spans and deliberately does not normalize the raw messages.

The malformed short-input rejection has different protocols (`obs-2vr`).
One fused competing-failure case, one nonfinite case and one untaken trap
also matched on the fields the trial exposes (`obs-1jz`).
The helper fixture uses four actual evaluation forms, and an overflow or
division-by-zero input each. Both stock modes expose only `committed\n`, then
the same structured class, operation, helper declaration and call span
(`obs-otm`). Each trial emitter refuses the fixture (`obs-s2g`).
The comparator rejects mutations of actual observed indices, declaration
spans and effect output; these are comparator checks, not injected compiler bugs.

## Limits

This is not full structured trial parity. The trial emits no structured
source span or effect sequence and does not build the controlled helper/effect
fixture. The effect oracle checks ordered visible stdout, not arbitrary
provider calls or all effect types. More malformed inputs, nonfinite values,
simultaneous failures and lazy control flow could expose other gaps. The
integrator reviewed the script and results independently of the author.
This does not establish parity on the unsupported trial cells.

## What would change this

Additional replay cases can expose more mismatches. A trial protocol exposing
structured origin and ordered effects is needed before claiming full parity.

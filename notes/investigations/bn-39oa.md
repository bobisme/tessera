# Where do tool acceptance and diagnostics disagree on the shared language fixtures?

**Final.** Case `case-2l2`, closed 2026-12-20. Answers `concl-l3g`, validated by a review in a separate session (`rev-458`); `concl-2vt`, validated by a review in a separate session (`rev-7vd`).

## Summary

`check --no-lean` rejected the valid separate signature on F32 energy.
The same body checked with an inline signature. The helper, indexed and
precision fixtures also disagree on the first diagnostic or its location.
The matrix covers the measured fixtures and tool policies.

**What to do:** Use the small fixtures to reproduce those gaps when
adding the application acceptance gates.

## Findings

### 1. Signature placement changes whether `check` accepts energy

The inline F32 control passed. The separate F64 control reproduced the
parser rejection. Precision alone does not explain the outcome.

`target/tmp/capability-controls.txt` lines 1–2 (`obs-34o`):
```text
target/tmp/inline-f32.tes exit=0: /home/bob/src/tessera/.maw/workspaces/bn-39oa/target/tmp/inline-f32.tes:energy: type checked; no proof for composite graph
target/tmp/separate-f64.tes exit=1: target/tmp/separate-f64.tes: line 1: expected ←, found ':'
```

### 2. First diagnostics differ in reason or source location

The helper error should point at the call. `check` reported an earlier
error in the helper body. For the precision mismatch, the editor
pointed at the declaration while `type` and `check` gave no line.

`target/tmp/capability-evidence.txt` lines 1–3 (`obs-2ou`):
```text
helpers_bad_arity type: rejected — tests/fixtures/backends/bad-helper.tes:line 3: tesMod0 expects one argument
helpers_bad_arity check: rejected — tests/fixtures/backends/bad-helper.tes:twice: tests/fixtures/backends/bad-helper.tes:line 1: expected a name, found '2'
helpers_bad_arity editor: rejected — line 3: twice expects one argument
```

`target/tmp/capability-evidence.txt` lines 19–21 (`obs-21z`):
```text
precision_mismatch type: rejected — expected Real, inferred F32
precision_mismatch check: rejected — tests/fixtures/backends/bad-precision.tes:main: expected Real, inferred F32
precision_mismatch editor: rejected — line 1: expected Real, inferred F32
```

## What else we considered

The signature-route explanation (`hyp-fs9`) remains open for the
diagnostic differences. The energy controls test only signature placement,
so they do not explain where the other tools chose to report an error.

## Limits

The paired signature control uses one energy body and one compiler build.
Only the first reported error is compared. `check --no-lean` did not
attempt a proof.

## What would change this

Rerun the fixtures after a change to check routing or diagnostic source
mapping. If the first diagnostic agrees in both line and reason, update
the measured matrix.

---
Terms: F32 is IEEE binary32; F64 is IEEE binary64. An inline signature
appears in the function header. A separate signature precedes the header.

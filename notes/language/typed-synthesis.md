# Synthesis for typed functions

Plan for `bn-2bl0`. Behavior and line numbers are from `f0f62a46`, before any
stage was built. Self-reviewed only.

**Status: stages 0 and 1 are done. Bob parked stages 2 and 3.** Stage 1
gives `tstat` working contracts on functions like `quantile`. Stages 2 and 3
are what `same(n) : Int → Int` needs, but they cannot help `quantile`, whose
arithmetic is on `Real`.

No synthesis code was written. `check` has no way to prove a clause about a
scalar function, so a search would have nothing sound to accept its answers
with. Building that proof step and a scalar search together is too much for
one change.

## What works today

"Typed" is not the dividing line. Functions of one integer vector mostly work,
and functions of scalars do not.

| Request | `synth` |
|---|---|
| `Vec Int n → Vec Int 3`, three smallest | Finds `xs → sort → take 3` |
| `Vec Int n → Vec Int n`, sorted permutation | Finds `xs → sort` |
| `Vec Int n → Int`, lower median by rank bounds | Finds `selectRank(1/2, lower)` |
| `Vec Int n → ⟨result: Real⟩`, mean | Finds `sum xs ÷ length xs` |
| `Vec Int n → Real`, the same mean | **Failed**: `expected Real, inferred ⟨result: Real⟩`. Fixed by stage 0 |
| `Int → Int`, `ensures result = n` | Refused: `typed contracts require signature checking` |
| `Int → Result Int String` | Refused with the same message |

There are two separate systems:

| | Integer vectors | Scalars |
|---|---|---|
| Program | `Graph`, whose slot 0 is the input vector (`src/lib.rs:377`) | `Plan` (`src/composite/scalars.rs`) |
| Clauses | Fixed vocabulary, translated at `src/modules/contracts.rs:436` | Any pure Boolean expression, parsed at `src/parser.rs:3657` |
| Proof of a clause | `State::implies` (`src/inference.rs:178`), then Lean | **None** |
| Running a clause | Yes | Yes, but only for functions returning `Result` (`contracts.rs:29`) |
| Search for counterexamples | `check` and `spec --json` | `spec --adequacy`, only for `Result` (`adequacy.rs:383`) |
| Is the specification complete? | `classify` (`src/inference/spec.rs:163`) | Sampled hints only |
| Synthesis | `Synthesis` holds a `Graph` (`src/inference/spec/program.rs:17`) | **None** |

### `check` accepts scalar contracts that are always false

This happened before stage 1:

```tessera
pub wrong(n) : Int → Result Int String
  spec
    ensures not isOk(result)
  ← Ok(n)
```

`tessera check` printed `type checked; no proof for composite graph` and exited
0. It did the same for two clauses that contradict each other. The function
fails only when it runs, or when someone asks for `spec --adequacy`.

## What opening the gate does

As an experiment, `has_result_contract` was widened by four lines to accept
plain scalar results. The change was then removed.

* `same`, `wrong` and `contradictory` on `Int → Int` ran. The last two stopped
  with `postcondition was false`.
* A helper `half(p) : Real → Real` had its `requires` enforced at the call, in
  the interpreter and in a native build.
* `pick(xs, p) : Seq Real × Real → Real`, the shape of `quantile`, ran its
  contract and rejected an empty sequence.
* All 1,727 tests that ran passed (116 skipped). None covers these new cases.
* **`check` exited 0 on `same(n) ← n + 1`**, which it refuses today.

The last point is why the gate must not be opened alone.

## Stages

### 0. Return a bare number from a vector (`bn-2ryq`, small): done

Tests: `typed_reports_return_the_declared_shape` in `tests/report.rs` and
`editor_fills_a_hole_that_returns_a_bare_number` in `tests/service.rs`. The
text below describes the behavior before the change.

`synthesize` in `src/inference/spec/report.rs:108` always writes a record.
`validate_candidate` (`contracts.rs:341`) compares that with the declared
`Real` and rejects it. Write a bare body when the only field is `result` and
the declaration is bare.

**Accept when** `synth`, `synth --write` and the editor action fill
`average(xs) : Vec Int n → Real` and the `sum-of … → Int` version, `check`
passes the result, and `→ ⟨result: Real⟩` still produces a record.

**For `tstat`:** nothing directly. It works on `Real`, and these report
formulas accept only `Int` vectors.

### 1. Contracts on plain scalar functions (`bn-3kk3`, medium): done

Functions with scalar signatures accept `requires` and `ensures`, and `check`
and the editor look for an input that breaks them. The
[guide](../../GUIDE.md#how-check-tests-a-scalar-contract) lists the messages.
The search is in `src/composite/scalars/contract_check.rs`. It runs the ordinary
interpreter with no provider, so no effect can happen.

| Acceptance case | Test |
|---|---|
| Correct, wrong and contradictory bodies, for `Result` too | `tests/scalar_contracts.rs` |
| Every value of a small type | `small_types_are_checked_for_every_input` |
| A body that always fails | `a_body_that_always_fails_is_not_reported_as_passing` |
| Interpreter and native builds agree on the first failure | `contract_cases` in `tests/native_deployment.rs` |
| `check` and the editor agree | `editor_reports_the_same_contract_findings_as_check` in `tests/service.rs` |

Three details were settled while building it:

* When every value of a small type was tried and no call can succeed, `check`
  fails. It already did so for vector contracts. With only some values tried, it
  says "not checked".
* `Real` and `Seq` arguments are tried. A wrapper around `std.stats.quantile`
  that promises a result between the smallest and largest item is tested on 76
  inputs.
* `spec --adequacy` still works only for `Result`.

**For `tstat`:** functions like `verdict` and typed wrappers around `quantile`
can declare and enforce contracts. `std.stats.quantile` itself cannot yet,
because it has no signature (`bn-1fk8`).

### 2. Prove integer clauses (`bn-3c71`, large, parked)

A new checker over `Plan` for `Int` and `Bool`: linear expressions,
comparisons and `if`, one path at a time. A clause only speaks about
successful returns, and checked arithmetic on a successful path equals exact
integer arithmetic, so linear algebra is sound there. The clause itself can
still overflow, which needs a separate check.

It must also judge a specification with no body: complete, ambiguous or
contradictory, with an example input for the last two. `Real` is excluded
because rounding breaks the algebra.

**Accept when** the clause in `same(n) ← n` is proved and not merely sampled,
`result ≥ n` with `requires n ≥ 0` is reported as ambiguous with two valid
results, `result = n` with `result = n + 1` is reported as contradictory, and
a mutation test confirms that no wrong body is proved.

**For `tstat`:** index and count helpers only. It cannot prove anything about
`quantile` or `verdict`.

### 3. Search for scalar bodies (`bn-27r6`, large, parked)

Let `Synthesis` hold a scalar program, which also affects `--write`
(`src/modules/edit.rs:34`), the editor action (`src/service/lsp.rs:769`) and
the text output. Propose bodies from arguments, small constants, `+`, `-`,
comparisons and `if`. Use counterexamples to discard them and accept only what
stage 2 proves.

**Accept when** it finds `larger(a, b)` from three clauses: `result ≥ a`,
`result ≥ b`, and `result = a or result = b`. It must refuse the ambiguous and
contradictory specifications above. `same(n)` and `result = n + 1` should work
too, but they do not count as evidence: the clause already contains the body.

**For `tstat`:** nothing yet. `verdict` needs laws that relate two calls
(`bn-1mnd`), and `quantile` needs `Real`.

## Overlap with other work

`bn-8vtj` lets callers rely on a contracted vector helper and also edits
`contracts.rs` and `link.rs`. Stage 1 does not use its results, because scalar
callers already run the helper's clauses. Stage 2 should wait for it, so that
there is one rule for using a contract at a call.

## Bob's decisions

1. Do stages 0 and 1.
2. `check` fails when it finds an input that breaks a scalar contract, including
   `Result` contracts that passed before.
3. When it finds none, it passes and always says that this is not a proof.
4. Stages 2 and 3 stay parked. Resume when a real program has
   an integer function whose properties are clearly shorter than its code.
   None of the three `tstat` parts qualifies.

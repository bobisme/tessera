# Does recursion in native programs do what `tessera run` does, and does its verifier rule hold (bn-592ew)?

**Final.** Case `case-3f6`, closed 2026-12-26. Answer `concl-3w4`, validated by a
self-review. The review and its own review are by the same agent in the same session.

## Summary

1,872 random programs with recursion behave in native builds as in `tessera run`,
and I found no leak or double free. Nothing that landed has to be taken back.

I found two gaps that no program shows today:

1. **The verifier rule for the depth can be avoided through a plain function**
   (`obs-2al0`). Today the lowering refuses the only programs that would need
   this. `bn-19tya` will remove that refusal, so the rule should be closed first.
2. **No test notices if the places in a contract are named in the wrong order**
   (`obs-3v9x`). The order is right today. Revision 2 adds a test.

This is an agent's review of another agent's work. Bob has reviewed none of it.
I changed nothing on main.

**What to do:** Tell the author of `bn-19tya` about finding 1 before that work
lands. Apply the test for finding 2: `target/review/recursion-review/clause-test-1.patch`.

### Doubts first

- **Only a runtime with a smaller reserve reached the guard page.** With the usual
  reserve of 8 MiB I found no helper that does.
- **The regular expressions that I tried near the end of the stack are my own
  code**, so that part is no independent review.
- **Generated code has no AddressSanitizer.** The launcher and all allocations
  have it. A read through a stale pointer in generated code would be seen only if
  it changed a result.
- **My first random programs could not see wrong places.** They missed a planted
  wrong order of the callers (`obs-22cn`). I wrote a third generator, which
  notices it. 455 of the programs below are of that kind.
- **One planted fault did not compile**: a caller that keeps what it gave away.
  I did not repeat it.

## Findings

### 1. A plain function can start the depth again

`src/native_ssa/groups.rs` says that no more than 10,000 calls of members are
open. Its rules do not ensure that. A function of no group passes the depth 0,
even if a member called it. I made a module by hand in which a member `a` calls a
plain function, which calls a member of a second group with depth 0. The verifier
accepts it (`obs-2al0`).

The shape in Tessera is this program:

```tessera
use std.seq (range)
b(ts: Seq Int) → Int ← match ts
  [] → 0
  [x, ..rest] → 1 + b(rest)
h(k: Int) → Int ← 1 + b(range(0, k))
a(ts: Seq Int, k: Int) → Int ← match ts
  [] → h(k)
  [x, ..rest] → 1 + a(rest, k)
main(n: Int, k: Int) → Int ← a(range(0, n), k)
```

It works today, because `h` is expanded in place: with 5,000 and 5,000 both `run`
and native stop with "b calls itself more than 10000 deep". 33 runs of three such
programs agree (`obs-3r8f`). If `h` is compiled once, native builds refuse the
program and name `bn-19tya`. If that refusal goes and `h` gets no depth:

- native accepts up to 10,000 calls in each group, and `run` 10,000 in all;
- by reading, the first call of `b` also does not ask whether the stack has room,
  because only calls from inside a group ask.

The remedy that I suggest, not tried: a function that is reached from a member
and reaches a member takes the depth as well, and the verifier refuses a constant
depth in a function that a member can reach.

### 2. The order of places in a contract has no test

I moved the places of contract clauses behind those of the callers. All 3,263
tests of the whole suite passed (`obs-3v9x`; the tests for recursion alone:
`obs-xwj4`). The new test fails with that fault and passes without it (`obs-30ld`).
This program notices it with the input `[[],0]`:

```tessera
half(n: Int, k: Int) → Int ← quotient(n, k)
checked(n: Int, k: Int) → Int
  spec
    requires half(n, k) ≥ 0
    ensures half(result, k - 1) < 9
  ← n + k
f(ts: Seq Int, k: Int) → Int
  spec
    requires half(8, k) > 0
    ensures quotient(result, k - 3) < 50
  ← match ts
    [] → checked(k, k)
    [x, ..rest] → checked(x, k) + f(rest, k - x)
main(ts: Seq Int, k: Int) → Int ← f(ts, k)
```

Without the fault, it and two similar programs agree with `run` (`obs-2usb`).
The tests noticed the five other faults that I planted for this comparison.

## What held

Each random program ran with several inputs. I compared status, output and the
whole failure record with `run --json`.

| Programs that agree | Number | Evidence |
| --- | --- | --- |
| Lists | 498 | `obs-ods1` |
| Trees, maps, Bytes and matrices | 312 | `obs-9jix` |
| Lists, built with `--release` | 105 | `obs-n69b` |
| Failures in helpers and contracts, lists | 279 | `obs-ir3a` |
| Failures in helpers and contracts, trees | 176 | `obs-k8a7` |
| Launchers with much more inlining | 119 and 91 | `obs-lit2`, `obs-26ii` |
| Launchers with AddressSanitizer | 292 | `obs-1c6w` |

**Depth (attack 1).** I made 1,165 single changes to a module of a real program.
None that the verifier accepted lets the depth pass its bound (`obs-lwl7`). The
launcher refuses a member as an entry; I read this and its test, and did not
attack it further.

**Ownership (attack 2).** 171 list programs and 118 tree programs end with the
same number of live blocks for every input, also when an allocation is refused in
the middle (`obs-2bmi`, `obs-k4tu`). AddressSanitizer reports nothing. It does
report a double free that I forced in such a program (`obs-33dn`). When I made
the compiler lose an owner, the storage verifier refused the build (`obs-1qel`).

**Lengths (attack 3).** I found no path that uses a result before its length is
compared. My programs dropped the result, returned early with `?`, and put it in
Option, Result, records and maps.

**Places (attack 4).** They agree at depth 1, 2 and at the limit, with one and
two callers.

**Stack (attack 5).** With 10 MiB instead of 256, a program stops with
"f needs too much stack, 3641 calls deep" on both backends and releases
everything; in a task it also names the task (`obs-38u8`).

I then compiled a new, deeply nested regular expression at every call. With the
usual reserve it works at the last call that the stack allows, in and outside a
task, and the program ends with the stated failure (`obs-3hu0`). To see a hit, I
made the reserve smaller. With 128 KiB the program still ends as stated. With
64 KiB it ends with signal 11, without a message and without a wrong result
(`obs-36j1`). That this is the guard page I infer from the sizes. The real reserve
is 64 times the 128 KiB that were enough.

`run` itself needs about 1.5 MB for each open call of a program with 10,000
comparisons (`obs-ta8g`). At a depth of 9,999 it was killed at my memory limit,
while the native program finished. This is about `run`, not about this change.

## Limits

- Testing cannot show that there are no errors. I set no standard for enough
  programs before the search. My first answer (`concl-ws1`) said that no program
  differs; `concl-3w4` replaced it and says only what I measured.
- I tested main at `c9907c213` with `mut-1.patch` and `len-2.patch`. The files for
  recursion are the same in `71a67b88a`. Changes after that are not covered.
- Up to half of the programs of a kind did not type and gave no evidence. Native
  builds refused others, mostly for matrix arithmetic (`bn-1xv0o`).
- Some evidence was copied from the output by hand; the observations say which.
- Not looked at: GPU and Rust builds, and systems other than x86-64 Linux.

## What would change this

A program whose native status, output or failure record differs from
`tessera run --json`.

---
Terms: a *group* is a set of functions that call each other, and a *member* is
one of them. A *plain* function belongs to no group. The *depth* is the number of
open calls of members. A *planted fault* is a line that I changed on purpose to
see whether a test notices. The *guard page* is memory at the end of the stack
that stops the program if it is touched.

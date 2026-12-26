# Which defects do array helpers beside text, the freeing of arrays, sums over pairs, standard input and env.get have in native builds (bn-1xv0o, bn-2t46h, bn-zmhn5, bn-1jhcv, bn-3bsq6)?

**Final.** Case `case-2hb`, closed 2026-12-26. Answer `concl-3rw`, validated by a self-review in the same session (`rev-2tw`).

## Summary

I found no wrong result, no crash, no leak and no way around a grant. 8,418
random programs behave as in `tessera run` (`obs-3kx2`, `obs-1ucb`), and access to standard
input and the environment follows the rule in 1,200 random packages (`obs-1ugl`).

I found one slow case: a native sum over pairs takes quadratic time when large
terms of both signs cancel (`obs-wzj5`, `bn-1fj42`).

This is an agent's review. Bob has reviewed none of it.

**What to do:** Decide whether `bn-1fj42` matters now. Nothing here has to be
taken back. One small test is missing; see finding 5.

### Doubts first

- **The freeing of arrays is the least tested by me.** I planted three wrong
  lifetimes. The project's own test noticed all of them, my random programs none
  (`obs-166m`). By design, a wrong lifetime ends in an error and not in a wrong value;
  I checked that only by reading.
- **My first random programs were too narrow.** They hardly ever combined arrays
  of different shapes, and noticed only 2 of 10 faults in helpers and arrays.
  I widened them. Then they noticed 6 of the 10. 3,376 of the 8,418 programs are
  of the wider kind.
- **A signal during a read of standard input** I tested only through two planted
  faults. The project's tests noticed both.
- I did not write this code, but I am an agent of the same project, and parts of
  the task scheduler below the read of standard input are mine.

## Findings

### 1. Helpers over arrays agree with `tessera run`

The programs call helpers over Int, F64 and F32 with up to three axes: products,
sums along an axis, broadcasting, softmax, gradients, helpers in helpers, in
loops and in branches. Each ran with both kinds of output. Half of the runs used
an allocator that fences freed memory (`obs-3kx2`, `obs-1ucb`).

- Arrays at the limit of 16,777,216 elements work, and one more is refused as in
  `run` (`obs-ux2x`).
- The number of live blocks is the same after 10 and after 1,000 calls (`obs-20ud`).
- I refused one allocation in each of 65,770 runs. Every run ended with a stated
  failure or an abort that names memory (`obs-2mjr`).
- I suspected that a result named after an axis could have another length after
  broadcasting. The type checker prevents it: such a result gets a name of its
  own (`obs-59wu`).

### 2. Sums over pairs and windows are right

`run` and native changed together, so I compared both with plain loops that I
wrote for this review. 1,944 programs with inputs near the limit of 64 bits gave
the same value, or the same first failing pair (`obs-3dpe`).

`evidence-arrays.txt` line 25 (`obs-3dpe`):
```text
['1000', '3000'] {'deep': 56, 'pairs': 1278, 'windows': 666} {'succeeds': 39589, 'compared': 109400, 'fails': 9011}
```

### 3. One sum is quadratic in native builds

For `∑i,j (x[i] × x[j])` with values of 10⁹ and alternating signs (`obs-wzj5`):

| Values | `tessera run` | Native |
| --- | --- | --- |
| 10,000 | 0.01 s | 0.11 s |
| 20,000 | 0.02 s | 0.42 s |
| 40,000 | 0.03 s | 1.65 s |

With 200,000 similar values, native took 41 s and `run` 0.12 s (`obs-59wu`). The result
is right. By reading: native bounds a row by the sizes of its terms, and that
bound does not fit when the terms cancel. So it adds every pair. `run` decides
this sum in another way before that.

### 4. The grants hold

A read is allowed only if the launch, every reachable package with `[grants]`
and every task above allow it. I wrote this rule again and compared it with 1,200
random programs: 1,480 accesses were allowed and 3,701 denied, all as the rule
says (`obs-1ugl`). Names such as `A=B`, an empty name and `A` with a space at its end
give nothing away. 71 unusual launches behave as in `run` (`obs-l498`): closed
standard input, a directory, flags given twice, names that are not UTF-8.

The limits of a package that is imported but never called do not count. That is
documented, and the same in `run`. It surprised me: my first version of the rule
was wrong there.

### 5. The tests noticed 22 of 23 planted faults

The faults are in `obs-166m`. The one they missed: a read asks for one byte more at
once. If the input is longer than the limit and has an invalid byte before it,
the error is then `LimitExceeded` and not `InvalidUtf8`. A test with `\xffabcdef`
and a limit of 3 would notice it. On main, `run` and native agree there.

## Limits

- Testing cannot show that there are no errors.
- All of this ran on `5a49ecc01`. The launcher changed on main after that.
- I tested refused allocations and leaks only for arrays, not for standard input
  and `env.get`. The project's tests cover those.
- Not looked at: GPU and Rust builds, other systems than x86-64 GNU/Linux, a
  compiler built for release, and sums over pairs inside programs with text.
- I ran the 93 tests that belong to these parts, not the full suite.

## What would change this

A program whose native result differs from `tessera run`, or one that reads a name
or standard input without a grant.

---
Terms: a *helper* is a function that a program calls. *Broadcasting* repeats an
axis of length one to fit another array. A *planted fault* is a line that I
changed on purpose to see whether a test notices. A *grant* is a permission that
the launch, a package or a task gives.

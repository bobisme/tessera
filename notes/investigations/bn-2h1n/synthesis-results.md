# Tessera could not synthesize any of the three tstat parts

Results for the [attempts fixed in advance](synthesis.md) (`bn-2qv`), run at
`e67693e7`. Self-reviewed only.

**None of the three was synthesized as specified, so the stop rule applies.**
In every case the request was refused before any search ran. These results
say what `synth` can be asked, not how well it searches.

| Part | As specified | Closest request that works |
|---|---|---|
| Quantile | Refused | One input value at a fixed rank, such as 3/4. `Int` only, denominator at most 9, no interpolation |
| Mergeable summary | Refused | Count, sum and variance of one whole list. No `merge` |
| Regression verdict | Refused | None found |

The rank requests at 1/4, 1/2 and 3/4 returned programs that Lean certified.
They do not count as a success: `synthesis.md` ruled out the median as a fresh
test, and `bn-1yp0` recommends the interpolating rule. Requests for 9/10 and
19/20 were refused. The variance report is also an existing feature. Its
program makes a second pass over the data after finding the mean, so it does
not show how to combine chunks.

## Why they were refused

1. **Typed functions cannot be synthesized** (`bn-2bl0`). `synth` rejects even
   `same(n) : Int → Int` with `ensures result = n`, saying "typed contracts
   require signature checking". The quantile takes two arguments and the
   verdict takes three, so both need this.
2. **A contract describes one call** (`bn-1mnd`). Order invariance, merging and swapping
   the runs each compare two calls. A `spec` clause has no way to name the
   second call.
3. **The vocabulary is small** (`bn-1wja`, `bn-m4hr`). There is no minimum or maximum beside a count
   or sum. Asking for them as one-item lists works without `--certify`, but
   those cannot share a report with a count.

`property` tests can already state laws about two calls. In
[two_calls.tes](attempts/two_calls.tes), "reversing the input changes nothing"
caught a deliberately wrong function in eight draws. The same law on a correct
sum stopped on arithmetic overflow, because the generator draws extreme
integers. `synth` does not read `property` blocks. Connecting the two looks
like the smallest route to the second gap. That is a suggestion and has not
been tried.

## What was not measured

* **Author effort and speed.** With no synthesized version there was nothing
  to compare. `tessera-jce` will write the parts by hand.
* **Search quality** on these problems, since no search ran.
* **Every possible wording.** Most of the attempts are reworded or weakened
  versions, to separate a missing feature from a mistake in the request. Some
  other wording might be accepted.

## Decision

Pause new synthesis research on `bn-2gs6`. Resume when a real program needs a
function whose properties are clearly shorter than its code, and start with
typed functions and two-call laws. Of these three, the mergeable summary is
the best candidate: its split law is one line, and the missing field is
something Tessera would have to discover.

## Reproduce

```sh
mise x lean@4.36.0 -- python notes/investigations/bn-2h1n/attempts/run.py TESSERA
tessera test notes/investigations/bn-2h1n/attempts/two_calls.tes
```

The recorded output is in [results.txt](attempts/results.txt).

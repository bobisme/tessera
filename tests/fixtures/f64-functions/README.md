`cases.txt` has inputs of the F64 functions of `std.math` with their results. The
results are from MPFR 4.2.2: computed with 400 bits, then rounded to the nearest F64.
`tests/std_f64.rs` compares them with every bit of what Tessera returns.

A line is the function, one or two inputs, the result and the origin of the inputs.
Numbers are the 64 bits of an F64. `fails` is a result that is not finite. If the
crate `pxfm` returns another F64, the line ends with `pxfm` and that number, which is
the one that Tessera returns.

| Origin | Inputs |
|---|---|
| `edge` | 0 and -0, the smallest and largest numbers, subnormal ones, neighbors of multiples of π/2, and powers that are exact, near 1, or near the limits |
| `random` | from the ranges where each function is interesting |
| `hard` | of 24 million random inputs, those whose exact result is nearest to halfway between two F64 |
| `core-math` | from the [hard cases](https://github.com/mjonss/crmath/blob/main/testdata/hard_cases.txt) of CORE-MATH, in the copy of the project crmath (`LICENSE-core-math`) |

Another version of `pxfm` must not change a result unnoticed: that changes what
programs print. If the test fails after an update, that is a decision and belongs in
the release notes. Compare the new version with MPFR on many more inputs than these
first. Version 0.2.2 returned the nearest F64 for 36 million random inputs of each
function. For 175 of 56,774 published hard cases (173 of `power`, 2 of `sin`) it
returned the F64 next to that one. No result was further off.

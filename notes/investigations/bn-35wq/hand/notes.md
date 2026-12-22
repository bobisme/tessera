# Notes on the hand-written rules

60 rules, 10 per module. All pass on the original modules with seeds 0, 1 and 2.

## Rules that failed on the original code

- `report`, "a change with both medians shows them in order": `percent` stops with
  `non-finite Real value` (report.tes:29) for a tiny first median and a huge second
  one, about 1e-300 and 1e300. A table then fails to print at all. This may be a real
  defect. The delivered rule avoids it by bounding both medians.

Every other first-draft failure was a mistake in my rule or a language limit, below.

## Hard to express

- csv, chunk boundaries: there is no way to draw a cut inside another input. Cuts are
  drawn as Ints and reduced modulo the length. Limits are drawn small so that errors
  also occur. `requires` would have rejected too many trials.
- csv, error offsets: each expected offset had to be worked out by hand.
- csv, wrapped rows: the `not state.wrapped` test only avoids repeated work, as far as
  I can tell. No rule here notices its removal.
- report, `percent`: rounding would make text comparison fail, so inputs are multiples
  of 1/64, where the arithmetic is exact.
- summary: sums of arbitrary Reals depend on order and can overflow, so values are
  whole numbers under 1000. Rules do not cover fractional or extreme values.
- stats: tolerance is a fixed 1e-6 on small values. F32 inputs, and the index failure
  for an empty input or `p` outside 0..1, are not covered (an expected failure
  cannot be asserted here).
- text: `Builder` is opaque inside a Result, so a helper returns the finished strings.

## Language friction

- `filter` takes a mask, not a function. Passing a function gives
  `lambda expects 1 arguments, got 0`, which does not explain the mistake.
- `reverse` is not supported by the property interpreter on a `Seq` (`unsupported
  scalar operation`). I reordered with `sort` or `sortBy`.
- Some lambdas in a property that use another lambda's or binding's name failed with
  `unknown binding`. Moving the expression to a helper fixed it.
- `getOr` accepts Option but not std.text's Result, so a `match` helper was needed.
- No `all`, `any`, `count`, `range` or built-in sequence append.

## Method, for the comparison

- I tried 37 one-line mutations of my own against the full draft (seed 0). Three
  survived, all in csv. I then changed one rule, "a misplaced quote is reported where
  it goes wrong", which now catches two of them (non-ASCII text in an earlier field,
  and a byte-order mark). The third is the `not state.wrapped` case above.
- csv has nine helpers, more than the brief suggests, mostly to build input and
  collect rows.

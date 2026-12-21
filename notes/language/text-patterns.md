# Typed text patterns

Status: design agreed, not implemented (`bn-2ug0`). Implementation is
`bn-14uc`. Nothing on this page runs yet.

A pattern describes one line of text and names its typed fields:

```text
pub type Line ← ⟨a: String ∥ x: Int ∥ y: Real⟩

parseLine(s) : String → Result Line text.PatternError ←
  text.parse(p"{a:String} = {x:Int} + {y:Real}", s)
```

`parseLine("total = 3 + 4.5")` returns `Ok(⟨a: "total" ∥ x: 3 ∥ y: 4.5⟩)`.

Use a pattern for a single line with a fixed shape and flat fields. Use
`std.csv` for quoted columns once it exists, `std.json` for JSON, and
[`std.parse`](../../GUIDE.md#compose-streaming-grammars-with-stdparse) for
repetition, nesting, alternatives or streams.

## Why a separate `p` prefix

An f-string inserts existing values. A pattern creates new ones. In
`f"{a}"`, `a` must already be bound; in `p"{a:String}"`, it must not be
looked up at all. Different spellings keep that visible to readers, rename
and go to definition.

`p"…"` is a token only when `p` touches the quote, as with `f"…"`. Today
that text parses as calling a function named `p`. No Tessera file in the
repository does this. `p "text"` and `p("text")` remain calls.

Escapes and `{{`, `}}` work as in f-strings. Every field needs a type.

## Matching

Match left to right, once, and require the whole input to match.

| Part | Consumes |
|---|---|
| Literal | Exactly that text. Spaces are literal; nothing is trimmed or normalized. |
| `{n:Int}` | The longest `[+-]?[0-9]+` at this position, read by `text.parseInt`. |
| `{r:Real}` | The longest `[+-]?[0-9]+(.[0-9]+)?([eE][+-]?[0-9]+)?`, read by `text.parseReal`. |
| `{s:String}` | Up to the first occurrence of the next literal, or to the end of the input if the field is last. May be empty. |

There is no backtracking, so matching is linear in the input for a fixed
pattern, and a failure has one position.

| Pattern | Input | Result |
|---|---|---|
| `{a:String} = {x:Int} + {y:Real}` | `total = 3 + 4.5` | `a: "total"`, `x: 3`, `y: 4.5` |
| same | `a = b = 1 + 2.0` | error at byte 4: `x` expected an Int |
| same | `total = 3 + 4.5␠` | error at byte 15: expected end of input |
| `{lo:Int}-{hi:Int}` | `-3--4` | `lo: -3`, `hi: -4` |
| `{n:Real}{unit:String}` | `9.41ms` | `n: 9.41`, `unit: "ms"` |
| `finished in {secs:Real}s` | `finished in 0.32s` | `secs: 0.32` |

The alternative rule for numbers, reading up to the next literal, fails on
`-3--4` and cannot express `9.41ms`.

## Rejected when compiled

Each error points inside the pattern.

- A field with no type, an unknown type, or a repeated name.
- A `String` directly followed by another field: nothing marks its end.
- Two adjacent number fields.
- A number followed by a literal that could continue it, such as
  `{n:Int}0`, `{r:Real}.5` or `{r:Real}e{n:Int}`. `{r:Real}s` and a final
  `{r:Real}.` are fine.

A number directly followed by a `String` is allowed, for units.

## Errors

```text
pub type PatternError ← ⟨field: Option String ∥ span: ByteSpan ∥ code: PatternCode⟩
pub type PatternCode ←
  ExpectedLiteral(String) | ExpectedInt | ExpectedReal | OutOfRange | ExpectedEnd
```

`span` uses UTF-8 byte offsets, like the rest of `std.text`. `field` is
`None` for literals before the first field. If a `String` field's
terminator is missing, the error names that field and the literal it
wanted. Malformed input never raises a checked failure.

## Printing back

`parse(print(r)) = Ok(r)` does not hold for every record. With separator
` = `, printing `a: "p = q"` gives text that splits too early. Checking that
the value does not contain the separator is not enough. With `==`, the
value `x=` prints as `x===`, which splits after `x`. A `String` after a
number has the same problem if it starts with a digit.

The first version makes no round-trip promise; print with an f-string. A
later `text.print(pattern, record)` should return a `Result`, refuse a
record that would not read back, and so make the law hold whenever it
returns `Ok`. The exact condition is:

- the first occurrence of the next literal in `value ++ literal` is at the
  end of `value`, for every `String` field followed by a literal; and
- the longest number at the start of the printed remainder is the printed
  number itself, for every number field directly followed by a `String`.

## Left out of the first version

- Patterns as `match` arms. Useful for several line shapes; wait for a
  program that needs them. Until then, match on each `Result` in turn.
- Bounded integers and a whitespace-free word type. Check the parsed
  record instead. `examples/textFormats.tes` needs this for its names.
- Optional parts, repetition, flexible spacing, and number formats such as
  hexadecimal or a mandatory sign.
- Patterns stored in variables or built at run time. The pattern is written
  directly as the first argument of `text.parse`.

## Evidence

- `examples/textFormats.tes` parses one line shape,
  `{name} is {dx},{dy} from {base}`, in the last 92 lines of the file. It
  also validates names and requires signs, which a pattern does not.
- That comparison flatters patterns. With `parseInt`, `parseReal` and a
  "split at the first separator" helper in `std.text`, the example at the
  top would take about six lines instead of two. The remaining gain is that
  the shape is visible in one place and the errors need no code.
- A Python model of these rules parsed cargo test output, a log line and
  Advent of Code style lines as intended.
- On 300,000 generated pattern and record pairs that passed the compile-time
  checks, the round-trip condition above predicted success or failure every
  time. "Does not contain the separator" wrongly promised success for 1,887.
  Reading numbers up to the next literal lost 4,202 records, among patterns
  it can express, that the longest-number rule reads back.

The model tests the rules, not an implementation. `bn-14uc` needs its own
differential tests.

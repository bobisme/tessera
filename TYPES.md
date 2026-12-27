# Types and shapes in Tessera

For symbolic dimensions, broadcasting, transpose and matrix products, see
[multidimensional arrays](ARRAYS.md).

Run `tessera type` on an existing program without providing any data:

```sh
cargo run -q -- type examples/day1.tes
cargo run -q -- type examples/typed-mean.tes
```

The first program needs three distinct keys. The second accepts a vector
of integers and computes a real mean. Tessera reports `n > 0`, a checked
integer reduction and a finite division. An empty input still fails at
runtime. The type describes a **successful** result.

## Types inside a body

A body can state the type of a value, of the parameters of a lambda, and of a
local function:

```tessera
main(words: Seq String) → Int ←
  start : Map String Int ← mapFromEntries([])
  add(counts: Map String Int, word: String) → Map String Int ← mapInsert(word, 1, counts)
  counts ← fold(add, start, words)
  length(map(((_, n): (String, Int)) ↦ n, mapEntries(counts)))
```

The type is a check, as on a constant. It gives `[]`, `None()`, `mapFromEntries([])`
and `setFromItems([])` their type, and lets a literal be an `F64`, `F32`, `I64` or `U8`. It
converts nothing else: `m : I64 ← n` needs `toI64(n)` if `n` is an `Int`. A
wrong type gives one message, such as `'x' is declared String, but its value
is Int`.

- Write the type on the line of the name. The value can start on the next line.
- A lambda has a type on every parameter or on none. The type of a tuple
  pattern comes after it.
- A local function needs a type for each parameter and for its result. It can use
  the names above it, and it cannot call itself.
- A lambda or local function that is never called is checked if all its
  parameters have a type that leaves nothing open. A function, a type with `_`
  and a missing type leave something open.
- A type cannot use a length or a type parameter of the signature, such as `n` in
  `Vec Int n`. Write `Vec Int _`, or leave the type out. Programs that the
  array evaluator runs accept `n` for a value.
- A program that only the array evaluator can run, such as one with `transpose`,
  cannot have a type on a tuple pattern or on the result of a local function.

## Required constant extents

In a module signature, `extent(...)` computes a fixed integer dimension
before lowering. For example:

```tessera
twice(x) : Int → Int ← x × 2
pub main(xs) : Vec Int extent(iterate(2, 64, twice)) → Int ← length xs
```

This requires 256 elements, as does `extent(4 × 64)`. Use `exactDiv(12, 3)`
for an exact quotient. `/` and `÷` return `F64` and cannot supply an
extent. The evaluator accepts closed checked `Int` arithmetic, immutable
bindings and pure integer helpers without contracts. `iterate(count, initial,
step)` requires a positive count and a unary helper. It has no host providers.
Unknown dimensions remain unknown even in `0 × n`.

Each expression has a 65,536 step and cumulative expression-byte limit and
48 levels of nesting. A constant such as `size ← 64` can be used in one, as
in `extent(4 × size)`. `Project::required_extent` accepts a smaller step
budget and an explicit 32- or 64-bit target width. Its cache key includes
the evaluator version, target, limits and source snapshots of called
definitions. The CLI uses its native pointer width.

## Optional scalar folding

`tessera plan FILE.tes --explain` reports precomputed scalar values and
operations kept at runtime after a failed attempt or budget exhaustion.
For example, `if true then 6 × 7 else quotient(1, 0)` folds to `42`: the
unselected arm is type-checked but never executed. When an attempted fold fails, the original step retains its
checked failure and source location.

The interpreter and generated CPU kernels share the same decisions for
fixed-width `Int`, `Bool` and `Unit` expressions. `inspect` and source
coverage evaluate the original steps to show the source calculation. Floating
point, text, collection and host operations are evaluated at runtime.

The default budget visits up to 16,384 typed slots and block checks,
retains up to 65,536 logical bytes of decisions (64 per recorded
decision), folds at helper depth 32 or less and replaces up to 512
nonliteral slots. `composite::Program::parse_with_fold_budget` takes
explicit quotas for repeatable comparisons. These limits apply to the
optional pass after type-checking, including eligibility of already
inlined helper work. They do not limit the required frontend or runtime.

## Specify a boundary

Write an optional signature after a function's parameters, before `←`.
Here is [examples/typed.tes](examples/typed.tes):

```tessera
square(x) ← x²
apply(g, x) ← g(x)
report(x) : Vec Int[0..255] 8 → ⟨rows: Vec Int 2 ∥ power: Int⟩ ←
  stats ← ⟨rows: x → rowSum 4 ∥ squares: x → apply(square)⟩
  ⟨rows: stats.rows ∥ power: sum stats.squares⟩
```

```sh
cargo run -q -- type examples/typed.tes
# Vec Int[0..255] 8 → ⟨rows: Vec Int 2 ∥ power: Int⟩
#   %0 : Vec Int 8 [0, 255]
#   %1 : Vec Int 2 [0, 1020]
#   %2 : Vec Int 8 [0, 65025]
#   %3 : Int [0, 520200]
seq 1 8 | cargo run -q -- run examples/typed.tes
# ⟨rows: [10, 26], power: 204⟩
```

Changing `Vec Int 2` to `Vec Int 3` rejects the program before execution.
Feeding it nine values or a negative element fails the entry check. The
same checks apply to the interpreter, direct evaluation, edits, range
queries and generated `kernel`. Each range counts as a fresh input.

### Signature grammar

Write each parameter's type beside its name, or list the types after the
names. These two lines mean the same:

```text
split(line: String, at: Int) → Result (String, String) String ← ...
split(line, at) : String × Int → Result (String, String) String ← ...
```

Prefer the first when a function takes more than one parameter. Give every
parameter a type or none, and always give the result type. Put parentheses
around a parameter type that contains `×` or `→`. A function without
parameters is `zero() → Int ← 0`, and a constant is `limit : Int ← 100`. Hover, `exports` and `reference` show the
first form whichever you write.

| Position | Syntax |
| --- | --- |
| Input | `Vec I n` or `Vec I 8`, where `I` is an integer type |
| Integer | `Int`, `I64`, `U8`, `Int[-12..12]` (inclusive, no spaces) |
| Output | An integer type, `F64`, `Counts`, `Vec T D`, or an ordered record |
| Output vector | `T` is an integer type or `F64`. `D` is a fixed length, `n` for the symbolic input length, an inferred length expression or `_` for any length |
| Record | `⟨name: type ∥ other: type⟩`, in output order |

An `Int` has [any size](#int). [`I64`](#i64) and [`U8`](#u8) are types of their own.
Bounds such as `Int[0..255]` restrict the accepted values; the number is still an `Int`.
`F64` is the only name of the binary64 type. `Real` is reserved for exact real
numbers in specs, which do not exist yet, so using it as a type is an error.
F64 operations produce finite f64 values. `Counts` is the ordered
frequency table. Scalar expressions still appear as `⟨result: …⟩` at runtime.

### Scalar entries

An entry can declare scalar arguments separated by `×`, or `()` for no
arguments. Scalar types are `Bool`, `Unit`, the integer types above, `F64`,
`F32`, and the text types below. Numeric and Boolean entries
run with `run`, `inspect`, or a CPU executable built with
`build` read one whitespace-separated value per argument, in signature
order. Supply `true` or `false` for `Bool` and `()` for a `Unit` argument.
`not` requires `Bool`; `=` and `≠` compare values of the same kind.

```tessera
inc(x) : Int[0..255] → Int ← x + 1
```

Input `255` produces `256`: arithmetic on an `Int` with bounds gives an `Int`.
Use `toU8(x)` or `toInt[lo..hi](x)` to narrow with a range check. A number
from 0 to 255 written where a `U8` is needed is one, and a list of them, such
as `[0xe0, 1]` or `[]`, is `Bytes` where `Bytes` are needed.
`toInt(x)` also accepts a floating-point value when it is integral and fits
in `Int`. `toF64(x)` and `toF32(x)` explicitly convert numeric values to
floating point, rounding to the target precision and rejecting overflow.

`/` and `÷` on integers return `F64`. `quotient(a,b)` returns the integer
quotient rounded toward zero. Division by zero, overflow of an `I64` or `U8`
and non-finite floating results fail. Arithmetic on `F32` stays in `F32`;
mixing it with a typed `Int` or `F64` requires an explicit conversion. An
unbound literal can take its `F32` type from the other operand or the result
annotation, and `length(xs)` can take it from the other operand, so
`sum(xs) ÷ length(xs)` works for `F32`.

An `F64` holds every whole number up to 2⁵³, but not all above. So `+`, `-`, `×`
and `÷` between an `Int`, `I64` or `U8` and an `F64` need a conversion, unless
the number cannot be rounded:

| Converts by itself | Needs `toF64` |
|---|---|
| `x × 3`, `x ÷ length(xs)`, `x + (length(xs) - 1)` | `x × n` with `n: Int` → `x × toF64(n)` |
| `x × n` with `n: Int[0..100]` or `n: U8` | `xs - mean(xs)` with `xs: Seq Int` → `map(toF64, xs) - mean(xs)` |
| `x × i` with `i` from `0..<length(xs)` or `seq.enumerate` | `x - math.floor(x)` → `x - toF64(math.floor(x))` |

`toF64` gives the nearest `F64`, and of two equally near ones the even one.
`÷` between whole numbers needs no conversion: it gives the `F64` nearest to the
exact quotient, so `sum(xs) ÷ length(xs)` is rounded only once.

In `F32` array programs, arithmetic with `length` can be rounded without a
warning when an intermediate integer exceeds 2²⁴.

For entries using only executable native scalar types, `plan --rust` exports a standalone Rust kernel with
`kernel(&str)` and `kernel_with_warnings(&str)` taking the same textual
arguments as the CLI.

### Int

An `Int` is a whole number of any size, so `+`, `-`, `×`, `sum` and the like are
exact in `tessera run`, `inspect` and `test`: `product(1..=25)` is
15511210043330985984000000.

| Where | Size of an `Int` |
| --- | --- |
| `run`, `inspect`, `test` | At most 16777216 bits, about 5 million digits |
| A native executable without effects, tasks, `std.time`, `std.regex` or array programs | As in `run` |
| Any other executable from `build` | At most 64 bits |
| Numbers in the program and patterns, program input, `parseInt`, JSON and `std.schema`, `toInt` and `math.floor` of an `F64` | At most 64 bits for now |

An executable never rounds or wraps. Native code calculates with 64 bits. If an `Int`
needs more, a program without effects starts over with the evaluator of `tessera run`,
which it contains for this, and gives the same result or failure as `run`. Such a
number costs the time of the first attempt and then that of `run`.

The evaluator adds about 1.8 MB. Only programs in which an `Int` may need more than 64
bits have it, and `build` says so, with the first such place. To leave it out, use
`tessera build --no-large-int`, or in `tessera.toml`:

```toml
[build]
large-int = false
```

A program without it stops with class `resource_limit`: `this Int needs more than 64
bits, the limit of native builds; tessera run has no such limit`. So do programs with
effects, tasks or `std.time`, array programs, the Rust backend, and a run with `--max-memory`.
That includes a number on the way to a smaller result, as in
`sum([9223372036854775807, 1, -1])`. So such a program can pass `tessera test` and still
stop as an executable, or in `tessera bench`, which times one. Text can hold a larger
number: `f"{n}"` writes all its digits.

Arithmetic on numbers above 64 bits is slower and takes memory of its own. A range
of such numbers can have at most 4194304 items.

### I64

`I64` is a whole number of 64 bits, and its arithmetic stops on overflow everywhere.
Use it where the size matters, as in a file format or a hash.

Both sides of an operation have one type. A number written in the program, a
length and an `Int` with declared bounds take the type `I64` beside one, because
their values always fit. Any other `Int` needs a conversion:

```tessera
total(x, n, xs) : I64 × Int × Seq I64 → I64 ← x + 1 + length(xs) + toI64(n)
```

Without `toI64`, the check says `add cannot mix I64 and Int; write x + toI64(n)
or toInt(x) + n`. The same rule holds for comparisons, branches, list items, map
keys and arguments. `toInt(x)` and `toF64(x)` convert back. `map(toI64, xs)`
converts a sequence. `tryToI64(n)` from `std.math` returns `None()` instead of
failing.

`sum`, `quotient`, `fold` and `a..<b` keep the type of their operands. Lengths,
counts and the offsets of `enumerate` stay `Int`. Library functions with an `Int`
in their signature, such as `std.time.seconds`, need `toInt(x)`. `range`, `modulo`,
`remainder`, `gcd` and `powerInt` take either type and return the same one. An
index can have either type. `I64` has no form with bounds.

Arithmetic on lengths alone, such as `length(xs) × length(xs)`, is an `I64` where
its result is used as one, and an `Int` elsewhere. One such number cannot be a
result of both types; write `toInt(…)` around the `Int`.

### U8

`U8` is a whole number from 0 to 255. The items of `Bytes` are `U8`. Its
arithmetic stays in the type and stops outside that range:

```tessera
digit(b) : U8 → Int ← toInt(b) - 48
```

| Expression, with `b` a `U8` | Result |
| --- | --- |
| `b + 1` for 255 | Stops: `U8 overflow` |
| `toInt(b) + 1` for 255 | `256` |
| `b - 48` for 47 | Stops. `check` prints a note where this can happen |
| `toInt(b) - 48` for 47 | `-1` |
| `sum(bs)` | A `U8`; stops above 255 |
| `sum(map(toInt, bs))` | An `Int` |
| `toU8(n)` | Stops if `n` is not in 0..255 |
| `tryToU8(n)` from `std.math` | `None()` if `n` is not in 0..255 |

Use `U8` for bytes from a file, and `Int` for numbers you calculate with. The
rules for mixing are those of `I64`, but the `Int` beside a `U8` must fit in
0..255. `b < 58` works, `b + 300` and `b < length(xs)` do not. Library functions
such as `range` and `remainder` need `toInt(b)`, and `-b` is refused. Operations
that only [arrays](ARRAYS.md) have, such as `sumAxis`, do not take `U8` yet; use
`Int[0..255]` there. `std.schema` does not take `U8` fields yet. Bytes store one byte per item, a `Seq U8` stores eight.

`U8` replaces `Byte`, `UInt8` and `toByte`. The old names are errors that give the
new one, and `tessera migrate` replaces them. Programs that relied on `Byte`
arithmetic giving an `Int` need `toInt` or `Int[0..255]`.

`I8`, `I16`, `I32`, `U16`, `U32` and `U64` are not available yet. A program
may use these names for types of its own.

### Text and bytes

`Rune` holds one Unicode scalar (`'λ'` or `'\u{3bb}'`), `String` holds a
sequence of scalars, and `Bytes` holds arbitrary bytes. Neither string
literals nor conversions normalize text. `"e\u{301}"` and `"é"` compare
unequal. String ordering compares Unicode scalar sequences.

| Expression | Result |
| --- | --- |
| `length "こんにちは"` | `5` runes |
| `length(encodeUtf8("こんにちは"))` | `15` bytes |
| `s[i]`, `b[i]` | A `Rune` at rune offset `i` or a `U8` at byte offset `i` |
| `slice(start, end, s)` or `s → slice(start, end)` | A `String` over half-open rune offsets; the same operation on `Bytes` uses byte offsets |
| `toRunes(s)`, `fromRunes(rs)` | Convert explicitly between `String` and `Seq Rune` |
| `graphemes(s)` | A `Seq String` of extended grapheme clusters (Unicode 18.0.0), which can be counted, indexed or sliced |
| `text.words(s)` | Nonempty tokens split on Unicode 18.0.0 `White_Space`, preserving punctuation |
| `text.lower(s)` | Unicode 18.0.0 full default lowercase mapping with context, without locale tailoring or normalization |

Use `use std.text as text` for these and the
[search, normalization, and builder APIs](GUIDE.md#search-edit-and-build-unicode-text-with-stdtext),
or import individual operations. The UTF-8 operations and `toU8` are
also available through `use std.bytes as bytes`. `bytes.fromSeq` stores a
`Seq U8` as `Bytes`, and `bytes.toSeq` reads it back.

Offsets are zero-based. Negative or out-of-range indices and reversed
slices fail. String indexing and slicing may scan; neither splits a scalar.
`"e\u{301}"` has two runes and one grapheme.

`decodeUtf8(b)` returns `Result String Utf8Error`: `Ok(text)` on success or
`Err(Utf8Error(byteOffset: n))` with the zero-based start of the first
malformed sequence, including an incomplete trailing sequence. Test the
result with `isOk`, obtain the offset on failure with `utf8ErrorOffset`, or
use `utf8Or(fallback, result)` to supply a fallback. Only
`decodeUtf8Lossy(b)` replaces malformed sequences with U+FFFD.

Use scalar signatures with the CPU interpreter (`run`, `inspect`, `type`,
and `plan`). When an entry takes text values, the input is a single JSON
array in argument order: use JSON strings for `String` or single-scalar
`Rune`, arrays of integers from 0 to 255 for `Bytes`, arrays of strings for
`Seq Rune` or `Seq String`, and `null` for `Unit`. Numeric-only argument
formats are unchanged. Text is not available in generated kernels.

### Arithmetic on sequences

`sum` and `product` accept a `Seq` of numbers, so a parsed column can be summed
directly. So do `mean`, `variance` and `stddev` from `std.stats`, which convert
`Int` items to the nearest `F64` where they need to. They follow the
rules for a `Vec`: items are combined in order, `sum` of an empty sequence is 0,
and overflow fails with the item's index. They refuse a matrix, whose `length`
counts rows.

```text
use std.stats (mean)

deviations(xs) : Seq F64 → Seq F64 ← xs - mean(xs)
```

`quantile(xs, p)` and `median(xs)` accept a `Seq` of `Int` or `F64` and return a
`F64`. Between two items they interpolate linearly, like the default in NumPy and
R (type 7). An empty sequence, or `p` outside 0 to 1, fails with an index error.
Tessera has no NaN or infinite values, so there is no special case for them.

`+`, `-`, `×`, `÷` and `²` work on each item, with a number or with another
sequence of the same length. Different lengths fail when the program runs. To mix a
`Seq` with an array, convert it with `stack`.

### Reading CSV

`std.csv` reads a CSV file one chunk at a time. `feed` calls your function with
each complete row; `finish` reads the last row and returns the final value.

```text
use std.csv as csv

count(rows, row) : Int × csv.Row → Result Int csv.Error ← Ok(rows + 1)

rowsIn(input) : Bytes → Result Int csv.Error ←
  csv.read(count, 0, csv.defaults(), ["name"], input)
```

`read` handles a file already in memory. To keep memory bounded for a large file,
use `start`, `feed` and `finish`, as in [csv-totals.tes](examples/csv-totals.tes).
The result does not depend on where chunks end.

- The first row is the header. `csv.get(row, "ms")` finds a field by column name.
  A duplicate column, or a missing one listed as required, is an error.
- Quoting follows RFC 4180: a field containing a comma, quote or newline is
  quoted, and a quote inside it is doubled. A quote inside an unquoted field is an
  error. Lines end with LF or CRLF, and the last line ending is optional.
- Every row must have as many fields as the header. A blank line counts as one
  empty field, so it is an error unless the file has a single column.
- `Limits` bounds the bytes in a field, a row and the whole input.
- An error gives the row, the column if known, the byte offset and a code. The
  header is row 0. `csv.reject(row, "ms", "expected a number")` makes one for a
  value your program cannot use.

`std.csv` works in `tessera run` and in native builds.

### Sequences and collection literals

`Seq T` is an ordered, dynamically sized collection. The length is not
part of its type. Use `length(xs)`, `xs[i]`, and `slice(start, end, xs)`
to count, index, and slice it.

| Literal | Type or requirement |
| --- | --- |
| `["a", "long"]` | `Seq String` |
| `[[1, 2], [3, 4]]` | `Matrix Int 2 2`, stored as a dense rectangular array |
| `[[1], [2, 3]]` | Requires an explicit context such as `Seq (Seq Int)`; otherwise ragged |
| `[]` | An empty `Seq`, or an empty array if the context asks for one, such as `Matrix Int 0 3` |

A literal takes its type from what surrounds it: a declared type, the other
branch of an `if` or `match`, the other items of a list, the field that a record
update replaces, or an operation on sequences such as `seq.append`. So
`seq.append(rows, [row])` and `if done then Stop([x]) else Continue(xs)` need no
annotation. The table applies when none of these decides.

`a..<b` and `a..=b` are a `Seq Int`, and a list with `..xs` in it is a `Seq`.
See [ranges and lists](GUIDE.md#write-ranges-and-build-lists).

The state of a loop can start with a literal too. If a step changes the length
of a list in it, the literal is a `Seq`; otherwise it is a `Vec` that keeps its
length. `[]` and `None()` in a starting state take their type from the step:

```text
use std.seq as seq

main(xs: Seq Int) → ⟨seen: Seq Int ∥ last: Option Int⟩ ←
  fold((s, x) ↦ ⟨seen: seq.append(s.seen, [x]) ∥ last: Some(x)⟩, ⟨seen: [] ∥ last: None()⟩, xs)
```

A dense array can be used wherever a `Seq` is expected, because it is a list
whose length is known. This covers arguments, results of helpers, branches of
`if` and `match`, record fields, items of a list, and `=`. A matrix is read as
the sequence of its rows. Reading a one-dimensional array this way copies
nothing. The other direction is always explicit, because it checks the shape:

`stack(xs)` or `xs → stack` packs a sequence of scalars or rows into a
dense array. It checks that all rows have the same shape. For an empty
sequence, supply the row shape in the input type (`Seq (Vec Int 3)`) or in
the result type (`Matrix Int _ 3`). `Matrix Int 0 _` does not describe a
complete empty matrix shape.

`filter(keep, xs)` or `xs → filter(keep)` keeps the elements for which the
function `keep` returns true. `filter(mask, xs)` takes a Boolean mask instead,
and keeps the elements whose corresponding mask element is true. Mask and input lengths must agree. Filtering
a `Seq` returns a `Seq`; filtering a dense vector returns a dense vector with
a fresh dynamic length. Each `_` extent is independent.

These operations use the CPU interpreter. A signature with a collection
input takes one JSON array of arguments: each sequence is a JSON array of
elements, and dense inputs use nested JSON arrays in axis order. Collection
types in this interpreter support literal extents and `_`. General ranked
array kernels with symbolic dimensions use the [array backend](ARRAYS.md).

An entry whose inputs are all numbers or arrays of numbers also reads plain
numbers, whichever backend its body selects: `1 2 3` or `[[1,2,3]]`. See
[Input](GUIDE.md#input).

### Single-use streams

The CPU scalar interpreter can construct streams from a sequence or vector
with `streamFrom(xs)`, or lazily with `unfoldStream(step, seed)`. An unfold
step returns `Ok(Some((item, nextState)))` to yield, `Ok(None)` to end, or
`Err(error)` to stop. `nextState` must preserve the seed type.
`mapStream(mapper, stream)` transfers the continuation and invokes its
`Result`-returning mapper only for a yielded item.

```tessera
firstTwo(xs) : Seq Int → Result (Seq Int) Never ←
  xs → streamFrom → mapStream(x ↦ Ok(x + 1)) → takeUpTo(2)
```

`Stream T E` names the item and expected error types; `Never` is the empty
type for a producer with no expected errors. Callback effects are latent:
capture arguments are evaluated at construction, but callback effects are
charged to consumers that can pull. A checked failure still aborts execution.

`takeUpTo(n, stream)` consumes the stream, returns `Ok` with at most `n`
items, and releases the remaining continuation. It never pulls at `n = 0`
or to check for another item after reaching the bound. Negative bounds fail
with a checked precondition. `cancelStream(stream)` releases without
pulling. Dropping an unused stream on evaluation exit also releases it.
Streams cannot be traversed twice, stored inside ordinary values,
serialized, or passed through entry input or output. See
[stream execution and cancellation](notes/language/execution.md#state-transitions).
`std.fs.streamFile(chunkSize, path)` constructs a `Stream Bytes IOError`.
Its cursor is opened on the first pull, with a positive byte count per
chunk; `takeUpTo` releases it before returning the collected prefix or an error.

### Equality, masks, ordering and keys

`=` (`==`) and `≠` (`!=`) return one `Bool`. Operands must have compatible
types. A dense value compares by shape and cells, including when it has no
cells; unequal extents of the same rank compare false. Sequences compare by
length and corresponding values. Tuples compare by position; records
require the same labels and field order. Signed floating zero compares
equal to positive zero in both precisions.

`equalEach(a, b)` or `b → equalEach(a)` returns a dense Boolean mask.
Numeric `<`, `≤`, `>` and `≥` also return masks when at least one operand
is dense. Both forms broadcast trailing axes when extents agree, one is
singleton, or the axis is missing. Incompatible known extents fail type
checking; incompatible input-dependent extents fail at runtime. Masks
cannot serve as scalar conditions or links in a comparison chain. Use a
whole-value comparison to test equality, or consume the mask with an
operation that accepts it, such as `filter` for vectors.

Numbers of the same kind, runes and strings are ordered; tuples of
ordered components are lexicographic. `sort(xs)` orders a sequence of
these elements. For records, give a function that returns a comparable key:
`sortBy(row ↦ row.name, rows)`, or `rows → sortBy(row ↦ row.name)`. Tied items
keep their order. Tuples can serve as multi-part keys, as in
`row ↦ (0 - row.score, row.name)`. The first argument can also be a parallel
sequence or vector with one key per item.

`distinct(xs)` keeps the first occurrence of each key in a sequence or
vector. Hashable keys are integers (including integer refinements),
booleans, runes, strings, bytes, and tuples or records whose members
are all keys. Equal keys hash identically within a table; implementation
hashes are not identities. Floats are orderable but cannot be hash keys.
Secrets, closures and handles have no equality, ordering or key
operations in this interpreter.

The collection and product operations here use the CPU interpreter
with JSON arguments; write tuples as JSON arrays and records as JSON
objects with exactly the declared fields. Record order comes from the
type. Dense extents may be literals or independent `_` extents; an
[interpreter product entry](GUIDE.md#carry-aligned-columns-in-products)
can also share named extents. Generated
native kernels and nominal variant comparisons are outside these operations.

### Secret types

`Secret T` classifies a value. Programs cannot construct it from `T`, unwrap
it, or use ordinary comparison, hashing, formatting, or provider I/O on it.
The restriction applies to collections, tuples, records, options, results
and nominal variants that contain a Secret type, including through aliases
and opaque payloads. Checking the variant of a classified option or result
can disclose information. `match`, postfix `?`, `getOr`, and `mapErr`
therefore require public operands.
A projection keeps the selected field's type: a separate public field
remains public. A derived value can also be classified: taking the `length`
of `Seq (Secret String)` produces `Secret Int`.

A typed helper may accept or return classified data in an explicit
signature. Changing its signature to a public result cannot remove the
classification. `run` refuses to render a classified result and JSON
arguments cannot supply one. The CLI reports those failures before opening
the input. `inspect` and scalar coverage refuse plans with classified inputs
or intermediate slots, even if the result is public.
`type` and `plan` can still show the types. The CPU scalar interpreter
enforces these rules. An embedded host can also
[restrict information flow](GUIDE.md#restrict-information-flow-in-an-embedded-application)
for ordinary provider reads without changing their Tessera signatures.

### Maps, sets and text frequencies

`Map K V` and `Set K` use the same hashable keys as `distinct`: `Int`, `Bool`,
`Rune`, `String`, `Bytes`, and tuples, records, sequences and variants made of
them. `F64` and `Option` cannot be keys. Parenthesize
compound type arguments where needed, for example `Map (Int, String) (Seq Int)`.
Maps and sets compare by contents, regardless of insertion order. Iteration
follows insertion order: replacement keeps its position, and removal followed
by insertion appends. Updates return new values.

| Operation | Result |
|---|---|
| `mapFromEntries(entries)` | Build a map from a sequence of `(key, value)` pairs. Duplicates keep the first position and last value. `mapFromEntries([])` takes its types from its place. |
| `m → mapInsert(key, value)` / `m → mapRemove(key)` | Insert, replace or remove a map entry. Removing an absent key has no effect. |
| `m → mapGet(key)` / `mapEntries(m)` | Look up a value (checked failure if absent) or return a sequence of entries in insertion order. |
| `setFromItems(items)` | Build a set from a sequence or vector. Duplicate keys keep their first position. |
| `s → setInsert(key)` / `s → setRemove(key)` / `setItems(s)` | Insert or remove a key, or return a sequence of keys in insertion order. |
| `t → containsKey(key)` / `length(t)` | Test membership or count entries in a map or set. |

Map inputs use JSON `[[key, value], ...]`; set inputs use `[key, ...]`.
For example, a function with a single `Map String Int` argument reads
`[[["b",1],["a",2]]]`. Empty constructors such as `mapFromEntries([])`
need a type context.

In this interpreter, `frequencies(text)` counts Unicode scalars and returns
`Map Rune Int` in first-appearance order, without normalization. For
example, `mapEntries(frequencies("βaβ"))` returns `[('β', 2), ('a', 1)]`.
`frequencies` also counts hashable elements of a sequence or vector;
`Seq String` counts entire strings. The integer-vector pipeline's
`Counts` and `keysByCount` keep their existing behavior.
These operations, `distinct`, and `serializeSorted` are also available
through `use std.collections as collections`. The
[word-count example](examples/std-word-count.tes) lowercases and splits
text in Tessera before counting strings.

Use `serializeSorted(t)` for compact JSON text with explicitly sorted
keys, including nested maps and sets. Maps encode as arrays of `[key, value]`
pairs; sets encode as arrays of keys. Keys sort numerically for integers,
`false` before `true` for booleans, in scalar order for runes and strings,
and lexicographically for bytes, tuples and the fields of a record in
declaration order. Record values encode as JSON objects, dense values as
`{"shape":[...],"cells":[...]}` (row-major), and UTF-8 results as
`{"ok":...}` or `{"byteOffset":...}`. The text omits type tags and is not a
general-purpose round-trip format. Ordinary display and iteration keep
insertion order.

### Scalar control flow

```tessera
reciprocalOrZero(x) : F64 → F64 ← if x = 0 then 0.0 else 1.0 ÷ x
```

`if` requires a scalar `Bool`. Both arms must have a common scalar type,
and only the selected arm runs. On zero, the example returns zero.

An arm can be an indented block, whose bindings end with it. `else` aligns
with its statement or is deeper:

```tessera
main(k) : Int → String ←
  if k > 7 then "large"
  else
    digits ← f"{k}"
    f"{digits}!"
```

A block needs an `if` that starts its statement or its arm. Inside brackets
or after an operator, bind the `if` to a name first.

A block below the arrow of a binding gives its value in the same way:

```tessera
main(k) : Int → Int ←
  area ←
    side ← k + 1
    side * side
  area - 1
```

`and` (`∧`, `&&`) evaluates its right operand only when the left is true;
`or` (`∨`, `||`) only when the left is false. Both operands must be scalar
`Bool`. Comparisons bind tighter than `and`, which binds tighter than `or`.
`a < b ≤ c` evaluates `b` once and skips `c` if `a < b` is false.
An exactly representable integer literal can take `F64` from the other
comparison operand.

These forms run in the CPU interpreter and, for native scalar types, in
generated CPU kernels. The interpreter and native builds also accept arms that are
collections or products of a common type, with a scalar mask. `inspect` lists the operations that ran; `plan` labels
the lazy and strict operations.

## How inference works

The [refinement pass](src/types.rs) follows the graph in source order. Each
slot has a base type, an optional size and an optional inclusive interval.
For example, a vector with elements in `[-12,12]` has lag differences in
`[-24,24]`. On input length `n`, lag `k` yields `max(n-k,0)` elements,
complete windows yield `max(n-(k-1),0)`, and rows yield `floor(n/k)`.
`positive(%i)` and `distinct(%i)` identify lengths determined by the data
in slot `%i`. Equality uses fixed sizes and matching expressions; equivalent
formulas can require a dynamic check or a less specific annotation.

Binary arithmetic broadcasts scalars. Two vectors require equal lengths.
`type` reports incompatible fixed lengths and impossible fixed takes. With
a signature these diagnostics also block `build` and `run`. Existing
unannotated execution keeps its original runtime failure behavior.
The `check` lines are conservative arithmetic and shape obligations.
Contract checking and certification have their own commands and supported
fragment. Annotated programs use the composite frontend and cannot combine a
signature with `requires` or `ensures` yet.

## Generic helpers and local values

```tessera
twice(g, x) ← x → g → g
square(x) ← x²
report(x) ←
  p ← pair(x → twice(square), (sum x ÷ length x) → square)
  o ← some(p.first)
  ⟨fourth: getOr(o, x) ∥ meanSquared: p.second⟩
```

Here `square` works on both an integer vector and a real scalar. A helper
with two parameters accepts a named unary function first and the pipeline
value second. Calls such as `x → twice(sum)` fail because the second sum
would receive a scalar.

In typed scalar programs, an unannotated pure helper can be instantiated
independently at each use. Arithmetic requires supported numeric operands;
`same(a, b) ← a = b` requires equality (`Eq`) on two values of a common
type. For example, the same helper can compare two `Int` values and then
two `String` values. `same(None, None)` is ambiguous without a concrete
payload type; comparing `None` to an `Option Int` supplies that type.
`tessera type` checks these constraints through the reached calls, and
`inspect` shows their concrete operation types.

This polymorphism is rank one: each call to `apply(g, x) ← g(x)` may
instantiate a pure `g` independently, but within one call a function
parameter has one type. An effectful definition and a function obtained
by evaluating an effectful expression each retain one type across their
uses. Aliasing or partially applying a restricted function keeps that
restriction. Checked arithmetic can still fail in a pure helper.

### Functions that call themselves

A function may call itself, directly or through others, if every such call
goes to a smaller part of the value it was given. Tessera checks this before
the program runs, so a recursive function always finishes.

```text
type Tree ← Leaf(Int) | Node(Seq Tree)

total(tree: Tree) → Int ← match tree
  Leaf(n) → n
  Node(items) → sum(map(total, items))
```

A smaller part is a payload, field or item taken from a parameter, or the
rest of a list after `[_, ..rest]`. The arguments may change places, and one
may grow while another shrinks. `f(n - 1)` is refused, because an `Int` has no
parts; use `iterate`, `loopFuel` or a fold over a range. So is following names
through a table, because the entry found is not a part of the name.

A recursive function needs a signature with concrete types. It cannot take a
function (bn-zxb3j) or have effects. Data more than 10,000 calls deep fails
with a resource limit. Each call copies the rest of a list, so use a fold for
long lists. `tessera test --mutate` lists the functions that it leaves unchanged.

Native builds compile functions that call themselves or each other, also inside a
loop such as `map`. A few cases are refused by name (`bn-592ew`): a call in a
contract, `ensures` in a recursive function whose result declares a length, and
parameters or results that hold a file, a task or another resource.

A program that would be too large with every call expanded compiles some helpers
once and calls them, in native builds too. Such a helper is refused by name in a
contract, if it uses row origins (`bn-3j4s7`), and in a recursive function if it
calls a recursive one itself (`bn-19tya`).
The limit of 10,000 calls is the same, also in a task. Two failures can
come at another depth than in `tessera run`: a call that needs more than about
25 KB of stack stops earlier in a native build, and one that uses up the stack of
the interpreter goes on. Both say `needs too much stack`.

### Symbolic helper signatures

In a module with a concrete scalar entry, a helper signature can name the
types that its arguments must share:

```tessera
keep(x) : Type a → Type a ← x
choose(x, y) : Type a × Type a → Type a ← x
first(x, y) : Vec (Type a) n × Vec (Type a) n → Vec (Type a) n ← x
```

`Type a` names an inferred value type. A type declared with `type` is another
one than every other, also if both have the same cases, so `choose` refuses two
of them. A symbolic extent such as `n`
has kind `Nat`. Every symbol is local to its helper signature and must have
one kind there. Result symbols must be introduced by arguments. Each call
gets its own substitution; a later call can use a different type or extent. See the [runnable module fixture](tests/fixtures/polymorphism/kinded.tes).

Symbolic annotations can appear directly or in tuple and record signatures;
a dense element can use `(Type a)`. Scalar helpers infer a named extent from
a statically known dense axis. Use the ranked array path below for symbolic
execution shapes and runtime extent checks. The scalar checker also needs a
known type for `Type a`: a bare `None` cannot infer a payload type. Integer
refinements at a `Type a` occurrence are treated as `Int`. Generic variant
declarations, phantom parameters, and freshly minted dataset identities are
separate features.

### Typed array helpers

[Typed array helpers](ARRAYS.md#typed-array-helper-calls) take up to 64
positional numeric scalars or arrays by value. A complete call requires
the declared arity, numeric kind and rank. Use [explicit mapping](ARRAYS.md#map-elements-or-rows-explicitly)
to apply a scalar helper to a vector or a vector helper to matrix rows.
The array graph has one numeric kind
and precision; refined elements are supported at the entry but not in
helper parameters. Helper results can be numeric scalars, arrays, or
products of those values. Dimension names are local to the signature and
cannot double as parameter names.

The array compiler elaborates each call in the active graph using its
ordered argument slots, inferred shapes, and lexical references from the
defining module. The CPU interpreter and generated Rust reuse the forward
values of an earlier completed call with the same resolved definition
and specialization. Calls whose expanded body contains runtime shape guards,
`map`, `mapRows` or `compact` are excluded. The budgeted CPU runner
shares the payload and its lease for reused values. The reference graph
keeps its original slots. There is no persistent cache or reuse based
on runtime equality of distinct slots. Recursive expansion is diagnosed
with its call chain. Array lowering caps the active expansion stack at 64
definitions and graphs with typed helpers at 4,096 expanded helper calls.

Partial calls are resolved statically. Typed array helpers do not support
runtime closures or effect and specification bodies. Runtime helper shape
guards and call-local reshape extents require the CPU backend.

### Records and tuples

Concrete records are closed and ordered: two record types match when their
labels, order and member types all match. Use `r.total` to project a field. Tuples
use `(a, b)`, `(a,)` for one member, and `()` for `Unit`. Positions are
zero-based: `t.0` selects the first member. `pair(a, b)` still constructs
the record `⟨first: a ∥ second: b⟩`.

```text
type Stats ← ⟨total: Int ∥ count: Int⟩
main(xs) : Vec Int n → (Stats, Int) ←
  stats ← ⟨total: sum xs ∥ count: length xs⟩
  ⟨total: total ∥ count: _⟩ ← stats
  (_, count) ← (total, stats.count)
  (stats, count)
```

Destructuring binds each member of the matching record or tuple; `_` discards
a member. Every member is evaluated once, left to right, before projection
or destructuring. The value can be any expression of that shape, such as the
result of `fold` or of a helper, and the pattern must name every part in
order. A lambda parameter can take a tuple apart too: `((name, n)) ↦ n + 1`
has one parameter, a pair, and `(total, (x, y)) ↦ total + x * y` has two.

The parameter of a named function can do the same, also inside another tuple:

```tessera
dist((x, y): (Int, Int), scale: Int) → Int
  spec
    requires scale > 0 and x ≤ y
  ← (y - x) × scale
```

The type comes after the pattern, as after a name. In the older form each
pattern stands for one type: `dist((x, y), scale) : (Int, Int) × Int → Int`.
Contracts use the names in the pattern. The tuple itself has no name, so give
the parameter a name and write `(x, y) ← p` in the body if you need both. A
recursive call must pass a smaller part of an argument directly: a new tuple
around that part does not count as smaller.

A lambda that is bound to a name can have a longer body: a `match`, or bindings
and a last expression below the arrow. One inside brackets must fit on its line.

```tessera
main(xs: Seq Int) → Int ←
  step ← (total, item) ↦
    next ← total + item
    match (item > 0, total > 10)
      (true, false) → next
      _ → total
  fold(step, 0, xs)
```

Products can be nested, passed to helpers, and returned from helpers. `pub type` exports a transparent alias; import or re-export it
with `use` and inspect its expansion with `tessera exports PATH --expanded`.
Aliases currently take no type or dimension arguments.

With a typed scalar entry, an unannotated helper can impose a field
requirement on its input without naming its other fields. For example,
`bump(row) ← ⟨row ∥ price: row.price + 1⟩` is checked separately for each
concrete argument. The update has the base record's type, including its
field order. Each selected field must already exist, appear at most once in
the update, and accept its replacement without implicit conversion. The
base and replacements are evaluated once, in that order; replacement
expressions do not see changes made by other replacements.

This is call-site row inference: there are no open-row annotations, row
joins, or dynamic labels. Read an updated record with projection or `match`.
Updates apply to structural records. An opaque value can travel unchanged in
a field, but cannot be opened by an update.

The compiler limits expanded result and helper-call layouts to 65,536
nodes in total and rejects nesting at depth 96. A repeated binding can
describe many output paths even when the arithmetic is shared. Pairwise
verification checks the record and tuple structure before comparing leaves.

Interpreter entries can take product parameters as JSON tuples and records,
including dense leaves. Extent names in those signatures are local to the
entry and checked across all arguments before execution. A result extent
name must occur in an argument; its runtime check takes place after the body.
Use projections on a product supplied as JSON. `Vec String n` supports
axis-aligned labels on this interpreter path. Named scalar helper extents
still require statically known arguments.

Integer-vector entries can pass products to checked helpers. `run`,
`inspect` and CPU Rust export support nested results on their existing
numerical paths, and native builds in general.

### Option and Result

A checked call can stand on a line of its own when only its failure matters.
The function returns early if it is an `Err`; otherwise its value is dropped.
An expression of type `Unit` can stand alone too, such as `printOrFail("done")`.
So can an `if` or `match` whose arms are all one or the other. Any other value
must be used: `1 + positive(n)?` on a line of its own is an error.

```tessera
positive(n: Int) → Result Unit String ← if n > 0 then Ok(()) else Err("too small")

main(n: Int) → Result Int String ←
  positive(n)?
  Ok(n * 2)
```

In typed scalar programs, `Option T` has the values `Some(value)` and
`None`. `Result T E` has the values `Ok(value)` and `Err(error)`. These
values can be returned, passed to helpers, and stored in collections and
products. Write parentheses around compound type arguments when needed,
as in `Result (Option Int) LoadError`.

`match` checks that every possible case is handled, including nested
payload patterns. Results from UTF-8 decoding, fallible I/O and
`std.random.systemSeed` use the same `Ok` and `Err` cases.

```tessera
decode(bytes) : Bytes → Result Int Utf8Error ←
  text ← decodeUtf8(bytes)?
  Ok(length(text))
```

Postfix `?` extracts the `Ok` payload. On `Err`, it immediately returns
that error from the enclosing function or callback. The boundary must
return `Result` with the same error type or a closed `ErrorSet` containing
it. Use `value → mapErr(convert)` to change the error type; `convert` is
called only on `Err`. A constructor,
a unary helper, or an inline lambda such as `e ↦ Decode(e)` can serve as
the converter. `?` neither unwraps `Option` nor catches checked failures
such as arithmetic overflow. A whole body of `← ?` still denotes a hole.

`ErrorSet (A, B)` joins transparent, non-secret, non-parameterized
nominal types. Aliases can name a set or any of its members. Sets flatten
on substitution and compare independently of ordering or duplicates. The
error remains a value of its originating variant, with its existing
constructor and payload. `match` covers each member's constructor
and payload patterns, including when members reuse constructor names.

`getOr(option, fallback)` returns the optional payload or the fallback.
Both arguments are evaluated. `isOk(result)` tests the variant. If a local
result goes unused, including in `_ ← result`, Tessera warns. Use
`discard(result)` to explicitly consume a `Result` and return `Unit`.

`items → tryFold(step, seed)` calls a named step or a lambda
`(state, item) ↦ …` over a sequence or supported dense vector in logical
order. The step must return `Result` with the seed's state type as its
success type. An empty input yields `Ok(seed)`. Each `Ok` supplies the
next state; the first `Err` or checked failure skips the remaining items.

When passed as CLI arguments, these types use the JSON argument-array
convention: `null` or `{"some": value}` for options, and `{"ok": value}`
or `{"err": error}` for results. Errors such as `Utf8Error` and `IOError`
are constructed inside Tessera. A run exits with status 1 if its entry
returns `Err`, whatever the entry's name and with or without effects, in
`tessera run` and in every built executable; `--json` gives the structured
diagnostic. An `Err` inside another value, such as `Ok(Err(e))`, `Some(Err(e))`
or a tuple, is data and exits with status 0.
This feature runs in the scalar CPU interpreter.

Integer-vector programs also retain their static `some(value)` and `none()`
bindings, with the same strict fallback convention.

## Optimization and evidence

The native planner reads the same interval facts for distinct-key bitmaps.
Any interval containing at most 64 consecutive integers is injective modulo
64. The validated input range lets the generated loop omit a second span
test. [Byte sums](examples/bytes.tes) can fuse validation with accumulation:
if `255 × length ≤ Int.max`, every valid prefix fits. A speculative sum
is returned only after checking every element.

[Types.lean](verification/Types.lean) proves agreement of a shape checker
with list execution for arbitrary compositions of reverse, total map,
strict take and drop. It also proves the byte prefix bound. Drop models
length loss only. The proof does not cover the full Rust inference pass,
helper elaboration, floating point or native code. The test suite changes
the drop rule to addition and checks that Lean rejects it.

```sh
mise x lean@4.36.0 -- cargo test --test types -- --include-ignored
taskset -c 8 cargo run -q --example frozen
```

The [50 language cases](corpus/types.txt) have three tab-separated columns:
test name, signature and body. [The test](tests/types.rs) supplies common
helpers, expands `; ` to a new binding line, compiles all 50, and compares
both optimized paths with direct evaluation on eight inputs per case.
These are feature tests, including invalid inputs, with a shared parser.
The [separate performance regression run](performance/frozen/types.tsv)
used the unchanged [frozen protocol](performance/frozen/PROTOCOL.md):
50/50 within 2×, 32 faster than the handwritten Rust comparison, median
ratio 0.9065. This single run checks for regressions on unannotated
programs. It does not measure the overhead of annotations.

## Nominal variants

Use `type` with named cases to define a distinct type. Constructors accept their
payloads in order; a case with no payload can also be called with `()`. A
constructor without its arguments is a function, as in `map(UserId, ids)`.

```tessera
type UserId ← UserId(Int)
type Json ← Null | Number(Int) | ArrayNode(Seq Json)

main() : () → ⟨id: UserId ∥ tree: Json⟩ ←
  ⟨id: UserId(42) ∥ tree: ArrayNode([Null(), Number(7), ArrayNode([])])⟩
```

A long type can continue on indented lines, inside brackets or next to a `|`:

```tessera
type Shape ←
  | Circle(Int)
  | Square(Int)
  # A comment can stand between cases.
  | Label(String)

type Bounds ← ⟨
  low: Int ∥
  high: Int
⟩

main(n: Int) → Bounds ← ⟨low: n ∥ high: n + 1⟩
```

Run a nullary example with `tessera run example.tes </dev/null`. `type`,
`check --no-lean`, and `run` check constructor payloads and annotated
function boundaries. A `UserId` is distinct from `Int`, from other declared
types, and from the `UserId` in a different package revision. Import
renaming and re-exporting preserve its identity.

A case can hold its own type, directly or inside other types:

```tessera
type Expr ← Add(Expr, Expr) | Negate(Expr) | Number(Int)

value(e: Expr) → Int ← match e
  Add(a, b) → value(a) + value(b)
  Negate(a) → 0 - value(a)
  Number(n) → n

main(n: Int) → Int ← value(Add(Number(n), Negate(Number(1))))
```

At least one case must be able to end, as `Number` does. A cycle made only of
aliases is rejected; wrap one of them in a case, as in
`type Node ← Node(⟨name: String ∥ parent: Option Node⟩)`.

A public variant exports its cases. A public opaque variant exports its type
and keeps all its constructors private:

```tessera
pub opaque type UserId ← UserId(Int)
pub makeId(n) : Int → UserId ← UserId(n)
```

Consumers call `makeId` and can use `UserId` in signatures when the type is
publicly reachable. `exports --expanded` leaves opaque representations hidden.
Public signatures and transparent type definitions cannot expose private type
paths. A public function that uses variants needs an explicit signature.
Opaque values print as `<opaque UserId>`, and `inspect` is unavailable for
entries that can construct an opaque value.

Variants can be used with ordered host actions when an explicit provider is
supplied. The provider-backed interpreter preserves left-to-right actions,
checked failures, and lazy branches; scalar coverage records those same
branches. An opaque return value does not change a function's declared effects
or the [provider grants](GUIDE.md#inspect-possible-effects) required to run it.
Constructor payload extents can use `extent(...)`, resolved in the module that
declares the variant.

### Parameterized opaque variants

Declare type parameters in brackets and refer to them as `Type name` in
constructor payloads. An unused parameter is *phantom*: it distinguishes
types without storing another field.

```tessera
pub opaque type Box[item] ← BoxValue(Type item)
pub opaque type Money[currency] ← Cents(Int)
pub type USD ← USD()
pub type EUR ← EUR()

pub box(value) : Type item → Box[Type item] ← BoxValue(value)
pub dollars(n) : Int → Money[USD] ← Cents(n)
pub euros(n) : Int → Money[EUR] ← Cents(n)
```

Applications supply every argument. Arguments are invariant: `Money[USD]`
and `Money[EUR]` are distinct, and even a refinement of a payload type
does not make one application a subtype of another. A helper can bind a
shared currency with `Money[Type currency]` and specialize independently at
each call. The type's declaring module and revision still identify it
through imports, aliases and re-exports. An application can contain other
applications and ordinary types.

A constructor infers parameters from its payloads or uses a concrete
expected application, for example its enclosing function's declared
result. A constructor returned directly from a symbolic helper can also use
`Type` arguments bound by that call. Give a concrete signature to a
constructor whose phantom arguments cannot otherwise be determined.
Constructors and patterns remain private to the defining module.

Use a checked factory to establish an invariant before returning the opaque
value. For example, a `Port` factory can return `Err` for an out-of-range
integer and construct its `Int[1..65535]` payload on the successful path.
Consumers can refer to the opaque type and call its accessors without
repeating the range check. This is runtime validation by the factory; the
checker enforces the typed boundary and constructor visibility.

`Transaction[Ledger, Open]` and `Transaction[Ledger, Committed]` can model
protocol states the same way. This rejects passing a committed value where
an open value is required. The type parameter does not consume the original
open value, grant authority or carry a runtime type tag.

Parameterized variants are supported by `tessera run` and by native builds. Only
`Type` parameters on opaque variants are supported; a parameterized payload
cannot require an unconstrained type parameter to be a dense element or
hashable key. Nominal command-line inputs, serialization, native `.tes`
tests and proofs for these types are unsupported.

### Match patterns

```tessera
type Outcome ← Found(Int) | Missing
main(n) : Int → Int ←
  match if n = 0 then Missing else Found(n)
    Found(value) if value > 0 → value
    Found(value) → 0 - value
    Missing → 0
```

`match` evaluates the subject once, tries arms from top to bottom, and
evaluates a guard only after its pattern matches. Only the first arm with a
matching pattern and a true guard evaluates its body. Lowercase binders
are visible in their own guard and body; `_` discards a value. Repeated
binders in one pattern are errors. Arm results must have a common type.

Patterns include nominal constructors, `true` and `false`, `()`, tuples,
ordered records, integer literals and inclusive integer ranges such as
`0..255`. In patterns and types `..` includes the end. They also include text such as `"--by"`, runes such as `'_'`,
inclusive rune ranges such as `'a'..'z'`, and lists:

```tessera
command(name: String, files: Seq String) → String ←
  match (name, files)
    ("show", [path]) → path
    ("compare", [before, after]) → f"{before} {after}"
    ("join", [first, ..rest]) → fold((all, file) ↦ f"{all}+{file}", first, rest)
    _ → "usage"
```

`[a, b]` matches a list of exactly two items, and `[]` an empty one. `..` at
the end allows more items, and `..rest` names them. It cannot come first or in
the middle. A list pattern works on a `Seq` or a `Vec`, except that `..rest`
needs a `Seq`. Text is compared exactly, without Unicode normalization, and a
pattern cannot be an f-string.

Write `|` between patterns that share an arm. It works at any depth:

```tessera
literal(word: String, depth: Int) → Bool ← match (word, depth)
  ("true" | "false" | "null", 0 | 1) → true
  _ → false
```

Joined patterns cannot bind names, so write `_` there or give each its own
arm. One that can never match, because an earlier pattern covers it, is an
error.

Nested patterns are checked together. Every value of the subject's
type must be covered by an unguarded arm, and a preceding set of unguarded
arms must not make a later arm unreachable. An uncovered value is reported
as a witness; `_` in a witness denotes an uninspected value. Outside an
opaque variant's defining module, use a binder or wildcard for that value.
An `Int` has no largest value, so a `match` on one needs an arm such as `_`,
even after every number of 64 bits. `I64`, `U8` and `Int[0..9]` do not.

Put the subject and each arm header on their own lines. An arm body can
follow `→` or be an indented suite. Parenthesize a guard pipeline so its
arrows are distinguishable from the arm delimiter. Match runs in the
interpreter and in native builds; proofs for match are unavailable.

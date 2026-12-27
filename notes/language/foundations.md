# Foundations

Proposed rules for lexical syntax (`bn-1m04`), values (`bn-32ef`),
application (`bn-7h8m`), signatures (`bn-1g9n`) and shapes (`bn-16zh`).
Examples are design fixtures. See [current types](../../TYPES.md) and
[array semantics](../../ARRAYS.md) for executable syntax.

## Reading source

Read UTF-8 strictly. Preserve original bytes and line endings for ranges;
treat LF and CRLF as line breaks. Columns in stored spans are byte offsets,
half-open. Convert for the editor against the exact snapshot. Identifiers
are case-sensitive: an `XID_Start` character or `_`, followed by zero or
more `XID_Continue` characters, in NFC.
Reject a non-NFC identifier with the replacement spelling. Reserve bare `_`
for a wildcard and scan mathematical suffixes such as `²` separately from
names. Edition 1 pins Unicode 18.0.0 for XID, NFC and the UTS #39
confusable skeleton. Reject raw bidi controls, including in comments and
literals; use a Unicode escape where a literal supports escapes. Warn about
visually confusable declarations in one scope. Greek and Latin lookalikes
retain distinct bindings.

The parser, formatter and editor share [source scanning](../../src/source.rs).
In code, `#` comments to end of line;
`##` at the start of a top-level line attaches to the next declaration.
Ordinary comments may intervene; a blank line detaches and diagnoses.

| Input | Interpretation |
|---|---|
| `'λ'`, `'\u{3bb}'` | One scalar. Reject `''`, `'ab'`, surrogates and values above U+10FFFF. |
| `"x#y\n"` | Four runes including LF. Simple escapes: `\\`, `\"`, `\'`, `\n`, `\r`, `\t`, `\u{…}`. Reject unknown escapes. |
| `r"\d+"` | Three runes: a backslash is an ordinary character. One line; ends at the next `"` and cannot contain one. No raw f-strings. |
| `"cost {x}"` | Literal braces. Use `f"cost {x}"` for interpolation; double braces escape. Start with local names and field paths only, no implicit calls or secrets. |
| `"""…"""` | Multiline plain text. Opening and closing delimiters on own lines; strip closing indentation and opening newline, retain final content newline. Reject underindented nonblank lines. |
| `42`, `0x2a`, `1.5e-3` | Decimal or hexadecimal integers, decimal floats. Underscores only between digits. Sign is an operator; range-check a signed literal as a whole. |

`  μ ← "a#b" # c` has its string at bytes `[9,14)` and comment at
byte 15. A missing quote reports the opener, without consuming the next
definition. No interpolation in ordinary strings: JSON must round-trip.

The scanner retains literal spellings and [`lower_text`](../../src/source/literal.rs)
decodes them on demand. The [CPU scalar interpreter](../../TYPES.md#text-and-bytes)
executes plain text and rune expressions. Interpolated field paths retain
their source byte ranges for tooling. Scalar interpolation resolves local
paths and checks that the selected values are public before formatting them.

### Layout and precedence

```tessera
pub project(w, xs)
  : Matrix F32 k n
  × Matrix F32 m k
  → Matrix F32 m n
  spec
    requires k > 0
  ← xs @ w
```

Top-level headers begin at column one. Each suite chooses one greater
indent, siblings align, dedent returns to a prior level. Reject tabs in
leading whitespace. Format with two spaces. Ignore comments and blank
lines for block boundaries. Inside delimiters allow continuation lines.
After a header accept a hanging type beginning `:`, continued by `×` or
`→`, then optional `effects` and `spec` blocks in that order, then exactly
one `←`. A body can start there
or one level deeper. A leading pipeline arrow continues the preceding
expression at a deeper indent. A `then` or `else` line can align with its
statement or be deeper. After either word, a deeper line starts an arm that
is a suite, if the `if` starts its statement or arm. Report a misaligned `←` at the arrow
with the expected column. A `requires` outside `spec` is invalid.

Tightest first: field/index/call, postfix `²` and propagation `?`, unary
application to one atom with postfixes, prefix minus, multiplication
(`×`, `*`, `@`, `÷`, `/`), addition/subtraction, ranges (`a..<b`, `a..=b`),
comparisons, short-circuit Boolean operators, pipeline. Binary arithmetic and pipelines associate
left. Comparison chains evaluate each operand once, stopping on false.
`sum xs² + b → sqrt` means `sqrt(sum(xs²) + b)`. Write nested calls
with parentheses. Lambda bodies extend to the enclosing delimiter.
Signatures have a distinct type grammar. `← ?` is a whole missing body;
`readText(path)?` propagates a result. Neither is a wildcard.

Retain compact glyph pipelines as a recognized expression form. Tokenize
longest operators before single glyphs. Do not use whitespace alone to
distinguish multiplication and a call. Acceptance: parse, format twice,
compare syntax trees excluding trivia, verify identical second output,
comment attachment and exact literal contents. Preserve malformed input
when equivalence cannot be established.

## Values

| Family | Rule and boundary |
|---|---|
| `Bool`, `Unit` | Distinct from integers. No truthiness. `()` is the sole unit value. |
| `Int`, `Int[lo..hi]` | Exact whole numbers of any size in `run`, `inspect` and `test`. An executable stops with class `resource_limit` where a number needs more than 64 bits. Ranges refine inputs. Arithmetic widens refinements to `Int`. Narrow explicitly with a checked conversion. |
| `I64`, `U8` | Sized whole numbers (bn-3jfeo). Arithmetic stays in the type and stops on overflow: `U8` 255 plus 1 stops, and `toInt(b) + 1` is 256. |
| `F64`, `F32` | Finite binary64 and binary32. Same-kind operations preserve precision. Integer division with `÷` or `/` yields `F64`; integer quotient is explicit. Reject zero divisors and nonfinite results. |
| Mixed arithmetic | Convert an `Int` beside an `F64` only where that is provably exact: a literal, a length, a declared range or known bounds within 2⁵³. Refuse any other, which needs `toF64` (bn-264m9). `÷` of two integers rounds the exact quotient once. Require explicit casts for typed `F32` with `F64` or `Int`. Context may type a literal as `F32`. No cross-kind key equality. |
| `Rune`, `String`, `Bytes` | Scalar, valid Unicode sequence, byte sequence. No implicit decoding, normalization or replacement. `decodeUtf8` returns a result with first bad byte offset; lossy decoding is named. |

`length "こんにちは"` is 5; its UTF-8 encoding has 15 bytes. `e` followed
by U+0301 occupies two runes and one extended grapheme. It compares unequal
to precomposed `é`. String slicing uses rune offsets, may scan and never
splits a scalar. Offer explicit bytes, rune arrays and grapheme iteration.
Do not promise constant-time rune indexing.

`Vec T n` and `Matrix T m n` abbreviate fixed-rank arrays. Keep dense
rectangular storage for scalar arrays. `Seq T` has dynamic length and can
hold differently sized elements of one type. `["a","long"]` is `Seq String`.
`[[1,2],[3,4]]` is a matrix; `[[1],[2,3]]` is a shape error unless an
explicit sequence context requests `Seq (Seq Int)`. Never pad silently or
change collection kind based on runtime lengths. Empty literals need
context. Stacking a sequence checks equal extents and needs an element
shape when empty. Filtering returns a dynamically sized sequence or a
vector with a fresh existential extent where the operation declares one.

### Product and sum types

```tessera
type Point ← ⟨x: F64 ∥ y: F64⟩
type Lookup a ← Missing | Found(a)
type UserId ← UserId(Int)
```

Aliases are transparent. Tuples are positional; records are closed,
structural and ordered. Require matching labels, order and types; reorder
by explicit construction. Reject duplicate fields. Variants are nominal
by package instance and definition, including single-case wrappers. An
`Int` cannot substitute for `UserId`. Allow recursion through a variant
if some value of it is finite, e.g. `Neg(Expr)` beside `Num(Int)`; reject a
cycle of aliases. Opaque modules may export a type without its constructors.

Equality returns one `Bool` for equal-typed values with equality, including
shapes and all elements. Use `equalEach` for a mask. Preserve existing
elementwise numeric inequalities on arrays; reduce masks explicitly in
conditions. Order comparable scalars by numeric value or rune sequence;
tuples lexicographically. Require explicit sort keys for records and
variants. No implicit equality or hashing for closures, handles or secrets.
Canonicalize signed floating zero for equality and hashes. Hashable keys
start with integers, booleans, text, runes, bytes and immutable products of
keys. Exclude floating keys initially to avoid accidental rounded identities.

See [executable comparisons and keys](../../TYPES.md#equality-masks-ordering-and-keys)
for the CPU interpreter's array masks, structural comparison, `sortBy` and
`distinct`.

`Map K V` and `Set K` iterate by insertion order, independent of table
layout. Replacing preserves position, removal and reinsertion append.
Compare maps and sets by contents; serialize explicitly sorted keys where
canonical order matters. Equal keys must hash identically within a table;
never persist an implementation hash as identity. Test two insertion
orders for equal contents and distinct iteration orders.

See [executable maps, sets and text frequencies](../../TYPES.md#maps-sets-and-text-frequencies)
for the CPU interpreter's constructors, updates, iteration and sorted JSON encoding.

## Functions and shapes

### Application

Keep `mean xs`, `mean(xs)` and `xs → mean` equivalent. In a pipeline
**the flowing argument goes last**: `x → apply(square)` is
`apply(square,x)`, as in [typed.tes](../../examples/typed.tes).
`xs → project(w)` calls `project(w,xs)`. `take 3` fixes the count;
`take(3,xs)` is the full call. For a data-first definition use an explicit
lambda to change order. Never guess from matching types.

Evaluate the pipe input first, once, then stage and captured arguments
left to right. A direct call evaluates callee then arguments left to right.
The two spellings can differ in effect or failure order; a formatter must
not interchange them. Calls by value bind a prefix of arguments. Too few
produce a function when one is expected, otherwise diagnose missing
arguments; too many fail at the extra argument. `f()` invokes a nullary
function. No implicit invocation of a nullary function. A top-level name
without a parameter list is a value if its body is data (`limit ← 100`), and a
function if its body needs an input (`total ← sum`) or gives a function
(`double ← x ↦ x × 2`, `inc ← add(1)`).

The [execution guide](../../GUIDE.md#functions-and-shared-values) describes the
current lowering for these calls and its limits on function values.

### Existing helper paths

Use the implicit unary `mean` in [stats](../../examples/stats.tes) as the
baseline for input threading and sharing. Use the generic `square` and
higher-order `apply(g,x)` in [typed](../../examples/typed.tes) for passing
a function into a pipeline. The [parser](../../src/parser.rs) currently
checks helper arity and recursive expansion, and the specialized array
entry checks parameter count against its signature. Generalize these
paths around a resolved callee and an ordered argument list. A module
alias changes lookup only. Keep origin ranges for the callee, each actual
argument, capture and inline parent before specializing.

```tessera
scaleBy(k) ← x ↦ x × k
smallestThree ← sort → take 3
mean ← sum ÷ length
```

Within a point-free definition, stages expecting the implicit input consume
it; a pipeline threads each result onward. Resolve constants and captured
values normally. If both a function value and implicit application fit,
require explicit parameters. Capture immutable bindings at construction by
lexical identity. Capture does not rerun an initializer. Forbid escaping
borrowed resources. Generalize pure function definitions at their declaration;
effectful computed bindings remain monomorphic. Infer constraints such as
`Eq a` from equality and numeric operations from arithmetic. Start with
compiler-defined constraints and rank-one polymorphism. Defer user-defined
overload resolution, higher-rank types and polymorphic recursion.

### Rank and shape

Whole-value calls are the default. Only declared elementwise primitives
and their compositions broadcast. `square(xs)` can instantiate `x²` for
an array; a function **annotated** `Int → Int` needs `map` for a vector.
`mean(matrix)` needs a definition for that rank; `mapRows(mean,matrix)`
is explicit. Align elementwise trailing axes. Expand missing or literal
singleton axes, including `[0,3] + [1,3] → [0,3]`. A dynamic extent that
happens to be one does not justify a static rewrite. Matrix product
requires matching batch axes and inner dimension.

Bind dimensions in the signature, fresh per invocation. A repeated name
within it is one equality constraint. Parameters, dimensions and type
parameters cannot collide. Output `_` accepts an inferred extent without
equating separate occurrences. In reshape, `_` instead requests a unique
nonnegative solution. Check products for overflow and require exact
division. Reject ambiguity, including `0 × _ = 0`. Keep a runtime guard
when dynamic inputs can check a declared equality; do not equate unrelated
rigid caller symbols without evidence. `--dims` binds entry dimensions
only; infer a missing extent only if unique. Show inferred and residual
constraints in the expanded interface.

| Acceptance call | Expected inference or diagnostic |
|---|---|
| `a.mean([1,2])` and `b.mean([1,2,3])` with each declaring `n` | `a.n₁=2`, `b.n₂=3`; no exported global `n`. Repeat both with `a` to test fresh calls. |
| `project(w,x)` with `w:[3,4]`, `x:[2,3]` | Result `[2,4]`, also via imported `x → p.project(w)`. |
| `project(w,w)` with `w:[3,3]` | One input value, two uses, result `[3,3]`. Both contributions count in differentiation. |
| `project(w,x)` with `w:[3,4]`, `x:[2,5]` | `k=3 from w axis 0 conflicts with k=5 from x axis 1`; show both argument spans and declaration. |
| `project(w,1)` or `project(w,x,y)` | Expected rank two at argument 2 or extra argument 3. No fallback overload. |
| `project(w,project(v,x))` with `v` typed `F64` | Require `F32` at the inner argument, show its declaration and both calls. A same-named caller binding cannot replace a captured `v`. |
| Reshape `[12]` to `[_,3]`, `[11]` to `[_,3]` | Infer 4; reject remainder 2. `--dims k=4` cannot override `w:[3,4]`. |

Specialize by resolved definition, captured code, types, ranks, relevant
static dimensions, policies, effects and target. Dynamic captured data
are arguments, never part of a code key. Sharing a result also requires
identical operands, compatible evaluation order and purity. Detect recursive
expansion before generating code and report the call chain. Cap specialization
growth with an explicit diagnostic; never silently truncate a calculation.

### Measuring the signature problem

Counting the first line of each existing source, splitting inputs at `×`
and record fields at `∥`, gives:

| Source | Inputs | Output fields | Repeated projection type | Reverse projection |
|---|---:|---:|---|---|
| [stacked](../../examples/stacked.tes) | 41 | 39 | `Matrix F32 d 16` ×48 | `Matrix F32 16 d` ×16 |
| [batched](../../examples/batched.tes) | 42 | 39 | `Matrix F32 d 32` ×48 | `Matrix F32 32 d` ×16 |

Each program has 39 weight inputs mirrored by gradients. Infer local
results and unambiguous public signatures. At a public boundary prefer a
named structural alias when several fields travel together:

```tessera
type Head d h ← ⟨q: Matrix F32 d h ∥ k: Matrix F32 d h ∥ v: Matrix F32 d h ∥ out: Matrix F32 h d⟩
pub projectQ(head, x) : Head d h × Matrix F32 t d → Matrix F32 t h
  ← x @ head.q
```

One alias serves both widths. Expand aliases in `exports` on request.
Reject `type Loop d ← Loop d`, an output-only unbound `h`, or an ambiguous
precision in a public hole. Require an annotation where inference fails.
Spelling every result duplicates the weights; inferring everything obscures
intent at holes and external boundaries. Keep ordered field expansion
available for the current positional adapter. Compare expanded shapes,
element types, failures and gradients against both original programs.

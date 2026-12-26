# structured conflict at WRITING.md
# base blob: 2784e61eef85a613cc8aade7b238a0dc5df8273c
# side epoch blob: e8ca6d8ecd2f44c5e03158251c023e0a827b551e
# side large-ints blob: 253c19a86fc817440de2a18212cd3267738a9e48

# Writing a Tessera program

This page is enough for an ordinary program. Search [GUIDE.md](GUIDE.md) and [TYPES.md](TYPES.md) only for
what is missing here. Outside a `test`, `expression ⇒ value` shows a result and is not program syntax.

## A complete program

```tessera
use std.collections (groupBy)
use std.seq as seq
use std.text as text

# One sighting per line: bird, place, count.
type Sighting ← ⟨bird: String ∥ place: String ∥ count: Int⟩
type Read ← ⟨good: Seq Sighting ∥ problems: Seq String⟩

limit ← 500
places ← ["marsh", "lake", "forest"]

parseCount(word: String) → Result Int String ← match text.parseInt(word)
  Ok(n) if 1 ≤ n ≤ limit → Ok(n)
  Ok(n) → Err(f"{n} is not in 1 to {limit}")
  Err(_) → Err(f"\"{word}\" is not a number")

parseLine(line: String) → Result Sighting String ←
  match text.words(line)
    [bird, place, word] →
      count ← parseCount(word)?
      if seq.contains(place, places) then Ok(⟨bird: bird ∥ place: place ∥ count: count⟩)
      else Err(f"unknown place {place}")
    words → Err(f"expected 3 words, got {length(words)}")

readLine(state: Read, (index, line): (Int, String)) → Read ←
  if text.isBlank(line) then state
  else
    match parseLine(line)
      Ok(row) → ⟨state ∥ good: [..state.good, row]⟩
      Err(why) → ⟨state ∥ problems: [..state.problems, f"line {index + 1}: {why}"]⟩

birdRow((bird, rows): (String, Seq Sighting)) → String ←
  total ← sum(map(r ↦ r.count, rows))
  mean ← text.formatFixed(total / length(rows), 1)
  f"{text.padEnd(bird, 8, ' ')}{text.padStart(f"{total}", 5, ' ')}{text.padStart(mean, 7, ' ')}"

main(input: String) → String ←
  read ← fold(readLine, ⟨good: [] ∥ problems: []⟩, seq.enumerate(text.lines(input)))
  groups ← mapEntries(groupBy(r ↦ r.bird, read.good))
  # Most sightings first, then by name.
  sorted ← groups → sortBy(((bird, rows)) ↦ (0 - length(rows), bird))
  text.joinWith("\n", ["bird    total   mean", ..map(birdRow, sorted), ..read.problems])

test parseLine
  "good": "heron marsh 4" ⇒ Ok(⟨bird: "heron" ∥ place: "marsh" ∥ count: 4⟩)
  "short": "heron marsh" ⇒ Err("expected 3 words, got 2")

table(report: String) → Seq String ← filter(l ↦ not text.startsWith(l, "line "), text.lines(report))

property "the order of the lines does not change the table"
  for input: String
    turned ← text.joinWith("\n", reverse(text.lines(input)))
    assert table(main(turned)) = table(main(input))

property "each line that is not blank is counted or reported"
  for input: String
    read ← fold(readLine, ⟨good: [] ∥ problems: []⟩, seq.enumerate(text.lines(input)))
    assert length(read.good) + length(read.problems) = seq.count(l ↦ not text.isBlank(l), text.lines(input))
```

For the lines `owl forest 2`, `heron marsh 4`, `heron lake 11` and `owl desert 1` it returns

```text
bird    total   mean
heron      15    7.5
owl         2    2.0
line 4: unknown place desert
```

## Run, check, test

```sh
tessera run p.tes --text < in.txt  # main takes one String; prints its text
tessera test p.tes --examples cases.json  # examples, and properties on variations of them
tessera check p.tes --no-lean  # all errors at once
tessera fmt p.tes  # adds missing std imports
tessera test p.tes  # test blocks, and properties on random values
```

`main` can also return `Result String e`: an `Err` goes to stderr with exit status 1. For other types,
`run p.tes -` reads the arguments as a JSON list and prints `⟨result: …⟩`. `io.printOrFail(line)` from
`std.io` prints at once and needs `--stdout`, not `--text`.

`cases.json` for the program above (a `name` is optional):

```json
[{"input": "owl lake 2\n", "output": "bird    total   mean\nowl         2    2.0"}]
```

With several parameters, `input` is the list of arguments. An `output` that is not text is JSON.
`--only NAME` calls another function.

To check a tool:

1. Run the examples you were given. Add short cases for rules that meet, with outputs worked out
   from the request, not from the program.
2. Write 3 to 6 properties over `input: String`, as above. `--examples` runs them on 1,000 variations
   of the examples and shows the shortest input that fails. Good ones: amounts add up; a change of the
   input that must change nothing, or one known thing; one part computed again in a simple way.
3. If the variations rarely reach a rule, let a property add lines to `input` that do.
   `requires CONDITION` as its first line skips inputs; an `if` cannot hold an `assert`.
4. When a property fails, decide from the request whether it or the program is wrong.
5. Run one large input.

```tessera
use std.test (expectFailure)

second(xs: Seq Int) → Int ← xs[1]

test second
  "two": [4, 5] ⇒ 5

test "it needs two items"
  expectFailure(Bounds, second, () ↦ second([4]))
```

Other failure classes: `Arithmetic`, `Precondition`. To compare with an older `old.tes` beside this file,
mark its `main` as `pub` and write `use old (main as before)`.

## Definitions and expressions

- A definition starts in column one, in any order. Give every parameter and the result a type.
  Bodies are indented: bindings `name ← value`, then the result. A name is bound once per function.
- A binding can state its type, which also gives an empty value one: `seen : Set Int ← setFromItems([])`.
  Local functions: `double ← x ↦ x × 2`, `free(j: Int) → Bool ← j > n`. A constant is a top-level `limit ← 100`.
- Types: `Int` (64 bits), `F64`, `Bool`, `String`, `Rune` (one character, `'a'`), `Unit`, `Seq T`,
  `Map K V`, `Set K`, `Option T`, `Result T E`, tuples `(Int, String)`, functions `(Int × Int → Bool)`.
  Parenthesize a compound argument: `Seq (Seq Int)`, `Result (Option Int) String`.
- The arrows `←` `→` `↦` have no ASCII form. `*` `/` `==` `!=` `<=` `>=` also work for `×` `÷` `=` `≠` `≤` `≥`.
  Logic is `and`, `or`, `not(x)`.

```tessera
type Size ← ⟨w: Int ∥ h: Int⟩
type Shape ← Circle(Int) | Box(Size) | Group(Seq Shape) | Empty

grow(s: Size) → Size ← ⟨s ∥ h: s.h + 1⟩

area(shape: Shape) → Int ← match shape
  Circle(r) → 3 × r²
  Box(⟨w: w ∥ h: h⟩) if w = h → w²
  Box(size) → size.w × size.h
  Group(items) → sum(map(area, items))
  Empty → 0

size(n: Int) → String ←
  parity ← match n
    0 | 2 | 4 → "even"
    1..9 → "digit"
    _ → "large"
  if n > 99 then "huge"
  else
    text ← f"{n}"
    f"{text} {parity}"

grow(⟨w: 1 ∥ h: 2⟩) ⇒ ⟨w: 1 ∥ h: 3⟩
area(Group([Circle(1), Box(⟨w: 2 ∥ h: 5⟩), Empty])) ⇒ 13
size(12) ⇒ "12 large"
```

`match` must cover every case. Patterns: constructors, literals, `1..9` (inclusive),
tuples, whole records, `[]`, `[a, b]`, `[first, ..rest]`, a name or `_`.

A pipeline passes its value as the **last** argument; `_` puts it elsewhere:

```tessera
use std.text as text

[3, 1, 2] → sort → map(x ↦ x × 2) → filter(x ↦ x > 2) ⇒ [4, 6]
"- milk" → text.removePrefix(_, "- ") → length ⇒ 4
```

## Option and Result

`f(x)?` takes the value out of `Ok`, or returns the `Err` from the function. Both need the same error
type; `String` is simplest. For an `Option`, use `okOr`, `getOr` or `match`, not `?`.

```tessera
use std.option (okOr)
use std.seq as seq
use std.text as text

number(word: String) → Result Int String ← text.parseInt(word) → mapErr(_ ↦ f"bad number {word}")
numbers(words: Seq String) → Result (Seq Int) String ← tryFold((done, w) ↦ Ok([..done, number(w)?]), [], words)
third(words: Seq String) → Result Int String ←
  word ← okOr(seq.get(2, words), "too short")?
  number(word)

numbers(["1", "2"]) ⇒ Ok([1, 2])
numbers(["1", "x", "y"]) ⇒ Err("bad number x")
third(["1"]) ⇒ Err("too short")
getOr(seq.get(9, [1, 2]), 0) ⇒ 0
```

Overflow, division by zero, `xs[i]` or `slice` out of range and a missing key in `mapGet` stop
the program without an `Err`. Test first, or use `seq.get` and `mapLookup`.

## Loops

A fold's state can be a record or tuple.

```tessera
use std.collections as collections

type Seen ← ⟨keys: Set String ∥ twice: Seq String⟩
nothing : Seen ← ⟨keys: setFromItems([]) ∥ twice: []⟩

note(s: Seen, key: String) → Seen ←
  if containsKey(key, s.keys) then ⟨s ∥ twice: [..s.twice, key]⟩
  else ⟨s ∥ keys: setInsert(key, s.keys)⟩

tally(pairs: Seq (String, Int)) → Map String Int ←
  fold((m, (k, n)) ↦ mapInsert(k, getOr(collections.mapLookup(k, m), 0) + n, m), mapFromEntries([]), pairs)

fold(note, nothing, ["a", "b", "a"]).twice ⇒ ["a"]
mapEntries(tally([("a", 1), ("b", 2), ("a", 3)])) ⇒ [("a", 4), ("b", 2)]
foldWhile((s, x) ↦ if s > 9 then Stop(s) else Continue(s + x), 0, 1..=100) ⇒ 10
loopFuel(n ↦ if n > 99 then Stop(n) else Continue(n × 3), 50, 1) ⇒ Ok(243)
scan((s, x) ↦ s + x, 0, [1, 2]) ⇒ [1, 3]
[0, ..[7, 8], ..1..=3] ⇒ [0, 7, 8, 1, 2, 3]
```

An empty starting map or set needs a stated type, as in `nothing` and `tally`.
Recursion works only on part of an argument: a field, an item, `rest`. To count, fold over
`0..<n`. Until done: `loopFuel(step, limit, start)`; `Err(state)` at the limit. A named `step` returns
`Transition S R`: state, result.
Until stopped: `std.task.serve`, `std.time.every`.

## Library

Built in (`a`, `b`, `k`, `e`: any type):

```text
length(items: Seq a) → Int  # length("abc") ⇒ 3
map(f: (a → b), items: Seq a) → Seq b
filter(test: (a → Bool), items: Seq a) → Seq a
fold(step: (b × a → b), start: b, items: Seq a) → b
sum(items: Seq Int) → Int
sort(items: Seq a) → Seq a
sortBy(key: (a → k), items: Seq a) → Seq a  # key may be a tuple
reverse(items: Seq a) → Seq a
distinct(items: Seq a) → Seq a  # distinct([2, 1, 2]) ⇒ [2, 1]
slice(start: Int, end: Int, text: String) → String  # slice(1, 3, "abcd") ⇒ "bc"
quotient(a: Int, b: Int) → Int  # quotient(-7, 2) ⇒ -3
getOr(value: Option a, other: a) → a
mapErr(f: (e → b), result: Result a e) → Result a b
toF64(n: Int) → F64
toRunes(text: String) → Seq Rune
mapFromEntries(pairs: Seq (k, a)) → Map k a
mapEntries(table: Map k a) → Seq (k, a)  # in the order of insertion
mapInsert(key: k, value: a, table: Map k a) → Map k a
mapGet(key: k, table: Map k a) → a
containsKey(key: k, table: Map k a) → Bool  # also for a Set
setFromItems(items: Seq k) → Set k
setInsert(key: k, items: Set k) → Set k
```

<<<<<<< epoch (current)
`length`, `slice` and `xs[i]` take a `Seq` or a `String`. `/` gives an `F64`. Write `toF64(n) × 0.5`.
||||||| base
`length` and `slice` work on a `Seq` and a `String`, as does `xs[i]`. `/` gives an `F64`.
=======
`length` and `slice` work on a `Seq` and a `String`, as does `xs[i]`. `/` gives an `F64`. Write `toF64(n) × 0.5`, not `n × 0.5`.
>>>>>>> large-ints (workspace changes)

`use std.text as text`:

```text
lines(text: String) → Seq String  # lines("a\nb\n") ⇒ ["a", "b"]
words(text: String) → Seq String  # words(" a  b ") ⇒ ["a", "b"]
splitOn(text: String, separator: String) → Seq String  # splitOn("a,,b", ",") ⇒ ["a", "", "b"]
joinWith(separator: String, pieces: Seq String) → String
cut(text: String, separator: String) → Option (String, String)  # cut("a=b=c", "=") ⇒ Some(("a", "b=c"))
trim(text: String) → String
isBlank(text: String) → Bool
startsWith(text: String, prefix: String) → Bool
endsWith(text: String, suffix: String) → Bool
contains(text: String, part: String) → Bool
stripPrefix(text: String, prefix: String) → Option String  # stripPrefix("#7", "#") ⇒ Some("7")
removePrefix(text: String, prefix: String) → String  # unchanged without it; also removeSuffix
replaceAll(text: String, old: String, new: String) → String
lower(text: String) → String  # also upper
parseInt(text: String) → Result Int NumberError  # parseInt("+07") ⇒ Ok(7)
parseF64(text: String) → Result F64 NumberError  # parseF64("2.5") ⇒ Ok(2.5)
formatFixed(value: F64, places: Int) → String  # formatFixed(2.0, 2) ⇒ "2.00"
padStart(text: String, width: Int, fill: Rune) → String  # padStart("7", 3, '0') ⇒ "007"; also padEnd
isDigit(rune: Rune) → Bool  # also isLetter, isUpper, isLower, isSpace
codePoint(rune: Rune) → Int  # codePoint('a') ⇒ 97
fromRunes(runes: Seq Rune) → String
```

`use std.seq as seq`:

```text
enumerate(items: Seq a) → Seq (Int, a)  # enumerate(["x"]) ⇒ [(0, "x")]
contains(value: a, items: Seq a) → Bool
all(test: (a → Bool), items: Seq a) → Bool  # also any
count(test: (a → Bool), items: Seq a) → Int
find(test: (a → Bool), items: Seq a) → Option a
findIndex(test: (a → Bool), items: Seq a) → Option Int
indexOf(value: a, items: Seq a) → Option Int
get(index: Int, items: Seq a) → Option a  # also first(items), last(items)
set(index: Int, value: a, items: Seq a) → Option (Seq a)
take(count: Int, items: Seq a) → Seq a  # also drop, takeLast, dropLast
flatMap(f: (a → Seq b), items: Seq a) → Seq b
concat(parts: Seq (Seq a)) → Seq a
chunkBy(key: (a → k), items: Seq a) → Seq (k, Seq a)  # runs of equal keys
max(items: Seq a) → Option a  # also min
maxBy(key: (a → k), items: Seq a) → Option a  # also minBy
sortWith(compare: (a × a → Int), items: Seq a) → Seq a  # negative: the first one is first
```

`use std.collections as collections`, `std.option as option`, `std.math as math`, `std.date as date`, `std.regex as regex`:

```text
collections.groupBy(key: (a → k), items: Seq a) → Map k (Seq a)
collections.mapLookup(key: k, table: Map k a) → Option a
option.okOr(value: Option a, error: e) → Result a e
option.isSome(value: Option a) → Bool
option.values(options: Seq (Option a)) → Seq a  # option.values([Some(1), None()]) ⇒ [1]
math.remainder(a: Int, b: Int) → Int  # math.remainder(-7, 2) ⇒ -1
math.modulo(a: Int, b: Int) → Int  # math.modulo(-7, 2) ⇒ 1
math.max(a: k, b: k) → k  # also min
math.compare(a: k, b: k) → Int  # -1, 0 or 1
math.abs(n: Int) → Int
date.make(year: Int, month: Int, day: Int) → Option Date  # Date has the fields year, month, day
date.parseDate(text: String) → Option Date  # only the form 2024-02-28
date.formatDate(date: Date) → String
date.addDays(count: Int, date: Date) → Date
date.toDays(date: Date) → Int  # subtract two for the days between
date.weekday(date: Date) → Int  # 1 is Monday
regex.matches(text: String, pattern: String) → Bool  # regex.matches("a12", r"^[a-z][0-9]+$") ⇒ true
regex.split(text: String, pattern: String) → Seq String  # regex.split("a, b", ", *") ⇒ ["a", "b"]
```

## Text and numbers

```tessera
use std.math as math
use std.seq as seq
use std.text as text

digits(s: String) → Bool ← s ≠ "" and seq.all(text.isDigit, toRunes(s))
metres(cm: Int) → String ← f"{quotient(cm, 100)}.{text.padStart(f"{math.remainder(cm, 100)}", 2, '0')}"

digits("+7") ⇒ false
metres(1205) ⇒ "12.05"
f"{1 + 1} of {[1, 2]}, {{x}}" ⇒ "2 of [1, 2], {x}"
"C:\\a" = r"C:\a" ⇒ true
["b", "c", "a"] → sort → reverse ⇒ ["c", "b", "a"]
```

`parseInt` accepts a sign and leading zeros; test with `digits` if your format does not. Keep decimals exact
as an `Int` of hundredths, as in `metres` (for 0 or more). An f-string has no format after a colon.

## Common refusals

Here `;` stands for a new line.

| You wrote | Tessera says | Write |
|---|---|---|
| `remainder(7, 2)` | `unknown name 'remainder'; import it with` | run `tessera fmt`, or add the `use` line |
| `use std.math (quotient)` | `no export 'quotient'` | nothing: it is built in |
| `"n = " + 1` | `add needs numbers` | `f"n = {1}"` |
| `type P ← ⟨a: Int⟩; f() → P ← P(1)` | `'P' is a type alias, not a value` | `type P ← ⟨a: Int⟩; f() → P ← ⟨a: 1⟩` |
| `⟨a: 1, b: 2⟩` | `expected ∥, found ','` | `⟨a: 1 ∥ b: 2⟩` |
| `f(p: Int × Int) → Int ← 1` | `put parentheses around a parameter type` | `f(p: (Int, Int)) → Int ← p.0` |
| `f(n: Int) → Int ← n / 2` | `expected result: Int, inferred result: F64` | `f(n: Int) → Int ← quotient(n, 2)` |
| `f(n: Int) → Int ← if n = 0 then 0 else f(n - 1)` | `without a smaller argument` | `f(n: Int) → Int ← fold((s, i) ↦ s + i, 0, 0..<n)` |
| `f(s: String) → String ← s[0]` | `inferred result: Rune` | `f(s: String) → String ← slice(0, 1, s)` |

`needs a common arm type`: the branches of an `if` or `match` differ in type. A lambda inside brackets must fit on
one line; bind a longer one to a name. `shadows an edition 1 prelude name` only warns. A parameter
called `text` hides a module `text`: `unexpected '('`. A `##` line documents the definition below it; use
`#` for other comments.

## What does not exist

Mutation, `while`, `return`, `null`, exceptions, classes, default or named arguments, list comprehensions,
`%`, `!`, `+` on text, fractions, integers beyond 64 bits. Write record fields in declared order.

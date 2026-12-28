# Writing a Tessera program (stable version)

> **Decided, not built yet.** This page describes the language as it will be. The compiler of today speaks another version:
> see [WRITING.md](../../../WRITING.md). [CHANGES.md](CHANGES.md) lists every difference, with its bone and its order.
> If a bone says something else than this page, this page counts. A change to the language starts with a change here.
> *(proposed)* marks what is not decided.

This page is enough for an ordinary program. Outside a `test`, `expression ⇒ value` shows a result and is not program syntax.
`#` starts a comment, also as a heading between parts of a file. `##` lines document the definition right below them.

## A complete program

```tessera
## One sighting per line: bird, place, count.
type Sighting ← ⟨bird: String, place: String, count: I64⟩
## The lines read so far.
type Read ← ⟨good: Array Sighting, problems: Array String⟩

limit ← 500
places ← ["marsh", "lake", "forest"]

parseCount(word: String) → Result I64 String ←
  match I64.parse(word)
    Ok(n) if 1 ≤ n ≤ limit → Ok(n)
    Ok(n) → Err(f"{n} is not in 1 to {limit}")
    Err(_) → Err(f"\"{word}\" is not a number")

parseLine(line: String) → Result Sighting String ←
  match words(line)
    [bird, place, word] →
      count ← parseCount(word)?
      if place ∈ places then Ok(⟨bird, place, count⟩)
      else Err(f"unknown place {place}")
    found → Err(f"expected 3 words, got {length(found)}")

readLine(state: Read, (index, line): (I64, String)) → Read ←
  if isBlank(line) then state
  else
    match parseLine(line)
      Ok(row) → ⟨..state, good: [..state.good, row]⟩
      Err(why) → ⟨..state, problems: [..state.problems, f"line {index + 1}: {why}"]⟩

birdRow((bird, rows): (String, Array Sighting)) → String ←
  total ← sum(map(rows, r ↦ r.count))
  mean ← formatFixed(total ÷ length(rows), 1)
  f"{padEnd(bird, 8, ' ')}{padStart(f"{total}", 5, ' ')}{padStart(mean, 7, ' ')}"

main(input: String) → String ←
  read ← fold(enumerate(lines(input)), ⟨good: [], problems: []⟩, readLine)
  # Most sightings first, then by name.
  sorted ← read.good
    → groupBy(r ↦ r.bird)
    → entries
    → sortBy(((bird, rows)) ↦ (descending(length(rows)), bird))
  join(["bird    total   mean", ..map(sorted, birdRow), ..read.problems], "\n")

test parseLine
  "good": "heron marsh 4" ⇒ Ok(⟨bird: "heron", place: "marsh", count: 4⟩)
  "short": "heron marsh" ⇒ Err("expected 3 words, got 2")

property "each line that is not blank is counted or reported"
  for input: String
    read ← fold(enumerate(lines(input)), ⟨good: [], problems: []⟩, readLine)
    assert length(read.good) + length(read.problems) = count(lines(input), l ↦ ¬isBlank(l))
```

Three forms of test: rows for one function (a name, its arguments separated by commas, `⇒`, the result; the arguments and the
result can be any expressions; no brackets around the arguments, and a row ends with its line except inside brackets), a block with `assert`, and a property for random values of any type:

```tessera
test quotient
  "whole part": 7, 2 ⇒ 3

test "sorting and joining"
  words ← ["b", "a"]
  assert join(sort(words), "+") = "a+b"

test "it needs two items"
  expectFailure(Bounds, second, () ↦ second([4]))     # use std.test (expectFailure); also Arithmetic, Precondition, Assertion
```

A property may draw several values: `for n: I64, d: I64[1..=9]`. In a test nothing can return an `Err`, so write `must(...)`, not `?`.

For the lines `owl forest 2`, `heron marsh 4`, `heron lake 11` and `owl desert 1` it returns

```text
bird    total   mean
heron      15    7.5
owl         2    2.0
line 4: unknown place desert
```

`tessera run p.tes --text < in.txt` gives the input text to `main` and prints exactly the text it returns; it adds no newline.
`tessera build p.tes -o report` makes a command of it that does the same: `./report < in.txt`.

A program that uses `args` gets all words behind its name, as in `./scores a.csv`, or those behind `--` in
`tessera run scores.tes -- a.csv`. Every other program refuses them.

Only a `main(String) → String` takes plain text. A command whose `main` has any other parameters reads them from stdin as a JSON list:
`./add < in.json`, with `[2, 3]` in the file. It refuses empty input. Since stdin holds the arguments, `tessera build` refuses a
`main` that has parameters and also uses `stdin`.
`TESSERA_JSON=1 ./add < in.json` prints the result, or the error, as JSON.

**A program can do what the `uses` of its `main` says, and nothing else.** Nobody has to allow it at the start, and nobody can add to it.
Only the text that `main` takes and returns, its error and `debug` need no word there. To hold
it to certain files or servers, start it in a sandbox such as playpen. A file name that comes from a user, a file or the network
can lead anywhere, so check it before you use it.

To check a program, run the examples you were given, add short cases with outputs worked out from the request, write three to
six properties and run one large input. Read the request once more, sentence by sentence, against the program. Then you are done.
Do not write it again in another language to compare: in 61 programs that found two mistakes, and a misread rule is in both
versions. Tests and properties stay in the file, for whoever changes it next.

## The two rules behind every call

**1. The thing a function works on is its first argument.** A pipeline passes its value there.

```tessera
map([3, 1, 2], x ↦ x × 2) ⇒ [6, 2, 4]
[3, 1, 2] → sort → map(x ↦ x × 2) → filter(x ↦ x > 2) ⇒ [4, 6]
"a, b" → split(",") → map(trim) ⇒ ["a", "b"]
```

**2. The type of the first argument picks the function.** `map` of an `Array`, of an `Option` and of a `Result` are three
functions with one name. `length`, `contains` and `get` exist for several types too. Nothing has to be imported for this. No other argument and no
expected result has a say in it.

The full name is `Type.name`: `trim(line)` and `String.trim(line)` are the same call. Write the full name when there is no
first argument of that type yet, such as `Dict.from([("a", 1)])`, `Set.from([1, 2])` or `Array.repeat(3, 0)`, or to be clear.
A function can be passed by its name, short or full: `map(lines, trim)`, `map(texts, Date.parse)`, `map(found, Some)`.
`_` leaves a gap: `double ← Array.map(_, x ↦ x × 2)` is a function that waits for its array.

A function of your own file, or one that you import, comes first: if it takes a first argument of this type, the built-in
one is not looked at, and a mistake in the other arguments is an error. Your own types and cases come first too: a
`type Date` of yours goes on working if there is a built-in one some day. A value called `count` or `lines` does
not get in the way of the function `count(...)` or `lines(...)`.

## Definitions and expressions

- A definition starts in column one, in any order. Give every parameter and the result a type. A helper may leave them all out,
  a `pub` function may not.
  Bodies are indented: bindings `name ← value`, then the result. A binding can take a tuple or a record apart:
  `(whole, part) ← pair`. A name is bound once in its block; another arm next to it, a later `match` or another function may use it again.
- A binding can state its type, which an empty value needs: `seen: Set I64 ← Set.from([])`.
  Local functions: `double ← x ↦ x × 2`, `free(j: I64) → Bool ← j > n`. A constant is a top-level `limit ← 100`, or with its type `start: Game ← ⟨...⟩`;
  it may be any expression.
- `if a then b else c`, also `else if`. After `then`, `else` and the arrow of a `match` case, several lines may follow, indented:
  bindings, then the value.
- Types: `I64` (whole numbers of 64 bits), `I64[1..=9]` (a part of them), `BigInt` (whole numbers of any size), `F64`, `Bool`, `String`, `Rune` (one character, `'a'`), `Unit` (its value is `()`),
  `Array a`, `Dict k v`, `Set k`, `Option a`, `Result a e`, tuples `(I64, String)`, functions `(I64, I64) → Bool`.
  `pair.0` is the first part of a tuple.
  Put brackets around a compound argument: `Array (Array I64)`, `Result (Option I64) String`.
- A whole number written out is an `I64`, `count ← 42`, unless another number is wanted: `share: F64 ← 42`. There is no `Int`.
  An `I64` that would need more than 64 bits, about 9 × 10¹⁸, stops the program; it never wraps around. `BigInt` is for larger numbers;
  it comes after the first stable version.
  `sum` and `product` stop only if their result does not fit, not because of a step in between; a `fold` stops at the step.
  A `BigInt` calculates with an `I64`: `big × 2 + n`. But an `I64` does not become one by itself, so write `BigInt.from(a) × b`: `a × b` alone
  would be worked out in 64 bits first. Back it goes with `I64.from(big)`, an `Option`.
- An `I64[1..=9]` fits wherever an `I64` is wanted. The other way around, compare first: after `if 1 ≤ n ≤ 9 then` or in the case
  `1..=9 →` of a `match n`, `n` is an `I64[1..=9]`. `n + 1` is an `I64` again. A number written out fits if it lies in the range, `f(4)`, and what fits also fits
  inside a tuple or an array. `type Day ← I64[1..=7]` gives a range a name,
  and `Day.from(n)` an `Option Day`, for a number that was worked out.
- Types and cases start with a capital, everything else with a lowercase letter. Reserved: `if then else
  match for in is with and or not true false assert` (`with` has no use yet). `use pub opaque type test property`, and in packages
  `replaced deprecated group`, are special only at the start of a
  definition, `where uses shrinks requires ensures` only in signatures and below a type, and `as` behind a case.
- A binding may take its value from a `match` or an `if` that stands below it. Comments may stand between any two lines.
- An array may state its length: `Array I64 [3]`, or a name for it: `dot(a: Array I64 [n], b: Array I64 [n]) → I64` takes two
  arrays of equal length. If the compiler cannot know that they are equal, compare them first:
  `if length(a) = length(b) then dot(a, b) else ...`, or write `requires length(a) = length(b)` in your own signature.
  For grids and arithmetic with arrays see [Arrays of numbers](#arrays-of-numbers).
- `*` `/` `==` `!=` `<=` `>=` also work for `×` `÷` `=` `≠` `≤` `≥`, and `fmt` writes the signs. Logic is `a ∧ b`, `a ∨ b`, `¬a`; `and`, `or` and
  `not` mean the same. `x ∈ xs` and `x ∉ xs`, also `x in xs` and `x not in xs`, ask whether an array, a set or a
  text contains something, or a `Dict` a key. `-x` is a negative.
  `1 ≤ n ≤ 9` works, and so does `0 ≤ n < 9`. Texts are ordered by the code of their characters: digits, capitals, small letters.
- What binds closest comes first: `x?`, `f(x)`, `xs[i]`; `-x`, `¬x`; `×` `÷` `//` `@`; `+` `-`; `..<` `..=`; `=` `<` `∈` `is` and the like; `∧`; `∨`; `→`.
  So `wanted - got → abs` is `abs(wanted - got)`, and `¬` needs brackets in front of a comparison: `¬(a < b)`. `if`, `match` and a
  lambda reach as far as they can: in `if full then xs else ys → sort` only `ys` is sorted.
- Arguments are worked out from left to right, all of them: `getOr(found, fetch(url)?)` always fetches; use `match`. `∧` and `∨` stop early.
- `if` always has an `else`: `if verbose then io.print("reading")? else ()`. A line whose value nobody uses is refused, such as
  `io.print("reading")` without the `?`.
- An `F64` is seldom exact, `0.1 + 0.2` is not `0.3`. So compare it with a tolerance: `assert mean = 2.5 ± 0.01`, also item by item for
  arrays. Arrays of different lengths are not equal. `±` stands only behind `=` and `≠`; `+-` is the plain spelling.
- `÷` of whole numbers gives an `F64`: `7 ÷ 2 ⇒ 3.5`; of two `F32` an `F32`. Whole division is `7 // 2 ⇒ 3`; it rounds
  down, `-7 // 2 ⇒ -4`, and goes with `modulo`. `quotient` cuts toward zero and goes with `remainder`. An `F64` holds about 16 digits,
  so for exact results with larger numbers use `//`, not `÷`.
  An `I64` and an `F64` do not mix, except for a number written out and a `length`: write `F64.from(n) × x`.
- **The type you want comes first.** `F64.from(n)`, `String.from(runes)` and `Set.from(items)` make it of another value; `I64.parse(text)` and
  `Date.parse(text)` read a text and give a `Result`. Name such functions of your own types in the same way. `I64.from(2.7)` is refused:
  choose `round`, `floor`, `ceiling` or `truncate`.
- `[1, ..xs, ..(if long then [2] else [])]` puts the items of other arrays in.
- Inside brackets of any kind a line may end anywhere, and a function, `match` or `if` may take several lines:

```tessera
priced(rows: Array Row) → Array Row ←
  map(rows, row ↦
    price ← row.price × 2
    ⟨..row, price⟩)
```

## Records and cases

```tessera
type Size ← ⟨w: I64, h: I64⟩
type Shape ← Circle(I64) | Oval(I64, I64) | Box(Size) | Group(Array Shape) | Empty

grow(s: Size) → Size ← ⟨..s, h: s.h + 1⟩

area(shape: Shape) → I64 ← match shape
  Circle(r) → 3 × r²
  Oval(a, b) → 3 × a × b
  Box(⟨w, h⟩) if w = h → w²
  Box(size) → size.w × size.h
  Group(items) → sum(map(items, area))
  Empty → 0

grow(⟨w: 1, h: 2⟩) ⇒ ⟨w: 1, h: 3⟩
area(Group([Circle(1), Box(⟨w: 2, h: 5⟩), Empty])) ⇒ 13
```

- Fields are separated by commas, or each stands on its own line. `⟨w, h⟩` is short for `⟨w: w, h: h⟩`, also in patterns.
- `⟨..s, h: 5⟩` is `s` with another `h`. The old record stands first; at the end it is refused.
- A record pattern names every field, `above: _` if you do not need it.
- A field may have a default, a fixed value. Two dots at the end take the defaults of all fields that are not given:

```tessera
type Settings ← ⟨top: I64 ← 10, above: F64 ← 0.0⟩

slowest(runs, ⟨top: 2, ..⟩)      # above is 0.0
slowest(runs, ⟨..⟩)              # all defaults
```

  The dots know nothing of settings that you have already: `⟨..settings, top: 2⟩` keeps the others, `⟨top: 2, ..⟩` resets them.

  Without the dots every field has to be given, and with them those that have no default. Use defaults for settings, not for data: a
  missing price is a mistake and not `0.0`. Use the dots where you choose settings, not where you copy a record field by field: there
  the compiler should tell you about a new field.
- A record type is a type of its own: two types with the same fields cannot be mixed up. A record written out,
  such as `⟨w: 1, h: 2⟩`, fits any record type with these fields.
- Types can take types and lengths: `type Pair a b ← ⟨left: a, right: b⟩`, `type Image a [h, w] ← ⟨name: String, pixels: Array a [h, w]⟩`,
  used as `Pair String I64`, `Image F64 [480, 640]`.
- `type Names ← Array String` is only a second name for that type. For a number that must not be mixed up with others:
  `type Meters ← Meters(F64)`.
- A record type can state a rule for its values:

```tessera
type Score ← ⟨points: I64, most: I64⟩
  requires 0 ≤ points ≤ most
  requires most ≤ 1000
```

  Every `Score` keeps the rules, so a function that takes one need not check them. `⟨points: 6, most: 9⟩` is checked by the
  compiler. For values it cannot know, `Score.make(⟨points, most⟩)` gives a `Result Score BrokenRule`; `f"{why}"` of the error
  is the rule that is broken, such as `0 ≤ points ≤ most`. A plain record with such values is refused, and so is `⟨..score, points⟩`.
  Functions that stand below the type itself may write the plain record: the compiler proves the rule, or checks it when it runs
  and stops the program. For input use `make` there too, `Ok(Score.make(⟨points, most⟩)?)`; `check` names the places that it cannot prove.
  A rule may call your own functions. It is checked for each new value, also in a built program, unless the compiler can prove it.
  A broken rule stops the program and shows the rule with its values. `check` names the rules that go through a whole list.
- With `<` between them the cases have an order, the smallest first: `type Level ← Debug < Info < Warning`, `Low < High`. Then `level ≥ Info`,
  `sort` and `max` work. With `|` they have none, and the two do not mix. If some cases rank equally, write a function that gives a
  number, and `sortBy(things, place)`.
- `match` must cover every case. Patterns: cases, literals, `1..=9` and `1..<9`, `0 | 2 | 4` (also inside another pattern, and between
  cases, `Circle(_) | Box(_)`, but without names),
  tuples, records, `[]`, `[a, b]`, `["max", a, ..rest]`, `[..before, last]`, a name or `_`. A guard is `if` before the arrow and
  covers all alternatives of its line.
- A name in a pattern is always a new one. One that already has a value at this place is refused, be it a parameter, a binding
  above, a name of the pattern around it or a constant, also an imported one: `Some(limit)` would not compare
  with `limit`. Write `Some(n) if n = limit`. Only the matched name itself may come again: `match user` with `Some(user)`.
- `x is PATTERN` asks for one pattern and gives a `Bool`. Its names can be used where the test has succeeded, behind `∧` and `then`,
  and behind the arrow of a guard:

```tessera
if token is Name(text) ∧ length(text) > 3 then text else "?"
filter(shapes, s ↦ s is Circle(_))
assert loaded is Err(fs.NotFound)
```

  `is not` is the opposite and binds no names. To compare with a value, write `x = limit`: a lone name behind `is` is refused, and so
  is one that already exists, as in `x is Some(limit)`; write `x is Some(n) ∧ n = limit`. Instead of a chain of `if` and
  `else if` that asks the same value again, use `match`, which tells you about a case that you forgot.
- Tuples, records and the case of a type with only one can be taken apart in parameters too: `value(Meters(m): Meters) → F64 ← m`.

## Option and Result

`x?` takes the value out of `Ok`, or returns the `Err` from the nearest function or lambda. Where that returns an `Option`, it
does the same with `Some` and `None`. It may stand anywhere in an expression; after a pipeline, `a → f(b)?`, it covers all of it.

```tessera
type Problem ← TooShort | BadNumber(String)

number(word: String) → Result I64 Problem ← mapErr(I64.parse(word), _ ↦ BadNumber(word))
numbers(all: Array String) → Result (Array I64) Problem ← tryMap(all, number)
third(all: Array String) → Result I64 Problem ←
  word ← okOr(get(all, 2), TooShort)?
  number(word)

numbers(["1", "x", "y"]) ⇒ Err(BadNumber("x"))
third(["1"]) ⇒ Err(TooShort)
getOr(get([1, 2], 9), 0) ⇒ 0
map(Some(4), n ↦ n + 1) ⇒ Some(5)
```

`okOr` puts your own error in the place of `None` or of any other error: `okOr(Date.parse(day), "bad date")?`.

`okIf(condition, error)?` on a line of its own goes on if the condition is true and returns the error otherwise:

```tessera
checkName(name: String) → Result String String ←
  okIf(¬isEmpty(name), "empty name")?
  okIf(length(name) ≤ 20, f"{name} is too long")?
  Ok(lower(name))
```

A function that can fail in several ways lists them: `Result Config (IOError | Problem)`. `?` accepts each of them, and so
does a `Result` with one of them as the value of the function. A `match` on the error has to cover the cases of all. To wrap errors in a type of your own, use `mapErr(result, Read)?` with
`type LoadError ← Read(IOError) | Parse(Problem)`.

The cases of a type from another module or package carry its name, also in a pattern: `fs.NotFound`, `http.Status(code, body)`,
`rates.NoAnswer`. A type and its cases can be imported instead: `use rates (Problem)`. The standard library's types
may get new cases later, so a `match` on them needs a line `_`; `check` asks for it. The common ones of `IOError`: `fs.NotFound`,
`fs.Denied`, `fs.Exists`, `fs.NotEmpty`, `fs.DiskFull`, `fs.LimitExceeded`, `fs.InvalidText`, `io.Closed`.

Write `_` for the errors and let the tool list them: `→ Result Config _` and then `tessera check --fix`.

Toward the top of a program, `context(result, "reading a.csv")` turns any error into text with these words, a colon
and a space in front: `reading a.csv: NotFound`. A text goes in as it is, so contexts add up: `a.csv: line 4: bad amount`.

What can fail because of its input gives a `Result` or an `Option` under its plain name. `must(x)` takes the value out, or stops
the program with the error: `must(fs.readText("schema.sql"))`. Mistakes in the program stop it too: division by zero (also of an `F64`), an `I64` or an `F64` that gets too large, the root of a negative number, `xs[i]` or
`slice` out of range, a broken promise (see below). `get(xs, i)` gives an `Option`. A program that stops closes its files, runs
its cleanup and ends with code 101, also if it is a server.

A `Dict` never stops for a missing key: `ages["Ada"]` is short for `Dict.get(ages, "Ada")` and gives an `Option`. So write
`getOr(ages["Ada"], 0)`, `ages["Ada"]?`, a `match`, or `must(ages["Ada"])` if the key has to be there.

## Loops

```tessera
tally(pairs: Array (String, I64)) → Dict String I64 ←
  start: Dict String I64 ← Dict.from([])
  fold(pairs, start, (counts, (key, n)) ↦ insert(counts, key, getOr(get(counts, key), 0) + n))

entries(tally([("a", 1), ("b", 2), ("a", 3)])) ⇒ [("a", 4), ("b", 2)]
scan([1, 2], 0, (sum, x) ↦ sum + x) ⇒ [1, 3]
foldWhile(1..=100, 0, (sum, x) ↦ if sum > 9 then Stop(sum) else Continue(sum + x)) ⇒ 10
[0, ..[7, 8], ..1..=3] ⇒ [0, 7, 8, 1, 2, 3]
```

- To count, use a range: `0..<n` or `1..=n`. A range is an array.
- `for name in names` with lines below it does something for each item, and has no value. `?` in it leaves the function:

```tessera
greet(names: Array String) → Result Unit IOError
  uses stdout
  ←
  for name in names
    io.print(f"hello {name}")?
  Ok(())
```

- `foldWhile` and the two loops below take a step that gives `Continue(state)` or `Stop(answer)`. A `foldWhile` that never stops gives
  the last state.
- A loop until something is reached says what gets smaller in each round. The compiler proves that it does, or it is checked in each round:
  if the number does not get smaller, or goes below zero, the program stops and shows both numbers. `check` refuses only a loop that certainly
  does not get smaller:

```tessera
gcd(a: I64, b: I64) → I64 ←
  loopDecreasing((a, b), ((x, y)) ↦ abs(y), ((x, y)) ↦
    if y = 0 then Stop(x) else Continue((y, remainder(x, y))))
```

- To give up after a number of rounds: `loopFuel(start, 100, step)` gives `Ok(answer)`, or `Err(state)` at the limit:

```tessera
loopFuel(1, 50, n ↦ if n > 99 then Stop(n) else Continue(n × 3)) ⇒ Ok(243)
```

- `iterate(start, n, step)` applies a step `n` times: `iterate(1, 3, x ↦ x × 2) ⇒ 8`.
- A function may call itself on a part of its argument (a field, an item, `rest`), or on a smaller number. `shrinks` says which
  number, and it is proved or checked like that of a loop; it can be left out if one `I64` argument goes down in every call. A list that is
  split or filtered needs it: `shrinks length(xs)`. So do functions that call each other: each has its own `shrinks`, and its number has to be
  smaller than at its own call before:

```tessera
power(base: I64, n: I64) → I64
  shrinks n
  ← if n = 0 then 1 else base × power(base, n - 1)
```

## Files, output and other effects

A signature lists what a function does besides returning a value. Without `uses` it does nothing else.

```tessera
use std.cli
use std.fs
use std.io

type Problem ← BadLine(I64)

readScores(path: String) → Result (Array I64) (IOError | Problem)
  uses fs.read
  ←
  input ← fs.readText(path)?                      # at most 8 MiB; fs.lines(path) for more
  tryMap(enumerate(lines(input)), ((index, line)) ↦ mapErr(I64.parse(line), _ ↦ BadLine(index + 1)))

main() → Result Unit (cli.Exit | IOError)
  uses args, fs.read, stdout
  ←
  path ← okOr(get(cli.args(), 0), cli.exit(2, "usage: scores FILE"))?
  scores ← context(readScores(path), f"reading {path}") → mapErr(why ↦ cli.exit(1, why))?
  io.print(f"total {sum(scores)}")
```

- Effects: `args`, `env`, `stdin`, `stdout`, `stderr`, `fs.read`, `fs.write`, `fs.remove` (`fs` is all three), `process`, `net`, `time`, `random`, `task`.
  On one line with commas, or one on each line below `uses`. `tessera check --fix` adds missing ones and says where.
  A function that takes a function has the effects of what it is given: `map(xs, f)` needs no word about it.
- `cli.args()` is an `Array String` without the name of the program. If one is not valid text, this call stops
  the program with a message. `cli.rawArgs()` gives them as they are, for tools that take any file name.
- `env.get("HOME")` is an `Option String`: `None` if the variable is not set. It stops if the value is not valid text. `env.rawGet` gives a `Result` with the value as it is.
- `env.secret("API_KEY")` is an `Option (Secret String)`. A `Secret` cannot be printed, compared or turned into text; `check`
  refuses it. Only what needs one takes it, such as a header of a request. Text made with one is a `Secret` too: `f"Bearer {key}"`.
  `Secret.from(text)` makes one. Use it for every key and password.
- `debug(x)` prints to stderr in `run` and `test` and hands the value on. It needs no `uses`, and `tessera build` refuses it.
- `use std.fs` makes the module `fs` available; `use std.fs (readText)` a single name; `use self.report` a file of your own.
  `pub use self.report (total)` offers a name of another file as your own; it can be used in this file too.
  A type brings along the `pub` functions that stand below it.
- `Err(cli.exit(code, message))` from `main` prints the message to stderr and ends with that code, 1 to 125. A newline is
  added; an empty message prints nothing. `main` can also return `Result Unit String`: an `Err` is printed and ends with 1.
- `io.print(line)` adds a newline and gives a `Result Unit IOError`, so it can be the last line of `main`; in between, write
  `io.print(line)?`. The error output needs no entry in `uses` when it only comes from an `Err` of `main`.
- `←` may stand at the end of the last line of the signature, on a line of its own, or in front of a body that is one expression.
- To undo something whatever happens, also on Ctrl-C: `task.bracket(old, body, release)` calls `body(old)`, and then always
  `release(old, outcome)`, where `outcome` is `Ok(value)`, `Err(Failed)` or `Err(Canceled)`.

## Arrays of numbers

```tessera
## How far each prediction is off: one number for each row of `inputs`.
residuals(inputs: Array F64 [rows, columns], weights: Array F64 [columns], wanted: Array F64 [rows]) → Array F64 [rows]
  ← map(inputs, row ↦ sum(row × weights)) - wanted

grid ← [[1, 2, 3], [4, 5, 6]]
grid × 2 ⇒ [[2, 4, 6], [8, 10, 12]]
map(grid, sum) ⇒ [6, 15]                         # each row
map(transpose(grid), sum) ⇒ [5, 7, 9]            # each column
sum(flatten(grid)) ⇒ 21                          # everything
grid @ transpose(grid) ⇒ [[14, 32], [32, 77]]    # the product of two matrices; also of a matrix and an array
```

- **A grid is an array of rows.** `Array I64 [2, 3]` is exactly `Array (Array I64 [3]) [2]`, so every function sees rows: `length(grid)` is
  the number of rows, `grid[0]` the first one, `grid[0][2]` a number, and `map`, `filter` and `reverse` work on rows.
- `+ - × ÷`, `²` and `-x` work item by item. Two arrays need the same lengths, known to the compiler. A single number goes with every item.
  **Nothing is repeated to make sizes fit:** to add a row to every row, write `map(grid, row ↦ row + extra)`.
- Functions do not work item by item: `map(xs, abs)`, `map(row, F64.from)`.
- `sum(grid)` is refused, because a row has no `0`: that depends on its length. Say which sum you mean, as above.
- **What the compiler knows about lengths:** arrays written out; names in signatures; `map`, `tryMap`, `sort`, `reverse`, `enumerate`, `scan`, `set`,
  `swap` and the operators keep a length, and so does `zip` of two arrays of equal length; `transpose` turns two around; `0..<n`, `Array.repeat(n, 0.0)` and
  `take(xs, n)` with the same `n` are equally long if there are so many; `[1.0, ..row]` has one more. `filter` loses it.
- A comparison tells it, in an `if`, a guard, an `okIf(...)?` or a `requires`: `length(a) = length(b)`, and for grids `size(a) = size(b)`, where
  `size(grid) ⇒ (2, 3)` gives rows and columns.
- In a signature a length may be a number that is handed over, or a sum: `zeros(n: I64) → Array F64 [n]`,
  `withOnes(table: Array F64 [m, n]) → Array F64 [m, n + 1]`.
- `_` is a length that nobody knows, `[_, _]` a grid of unknown size whose rows are equally long. `toGrid(rows)` gives a
  `Result (Array a [_, _]) Uneven` for rows that were read; `Uneven(index)` is the first row that is not as long as the one before.
- `reshape(xs, [rows, 3])` makes a grid of a plain array and stops if the count does not fit. A length named in the signature is a number
  in the body, and mixes with an `F64` as `length(xs)` does: `sum(xs) ÷ n`.

## Streams

A `Stream a e` is a list whose items arrive one at a time: the lines of a big file, or of your input. It never holds all of them.

```tessera
errors ← count(fs.lines("big.log"), line ↦ contains(line, "error"))?

first ← io.lines() → filter(line ↦ ¬isBlank(line)) → take(10) → toArray?
```

- `map`, `tryMap`, `filter`, `take` and `enumerate` give another stream and read nothing yet. `fold`, `tryFold`, `foldWhile`,
  `length`, `count`, `any`, `all`, `find` and `toArray` use it up and give a `Result`, because reading can fail.
- A stream can be used once; the compiler refuses a second use. For two results go through it once with `fold`, or keep the items with
  `toArray`. If you stop early or something fails, the file is closed. `Stream.cancel(s)` closes one that you do not use.
  `take(n)` reads nothing behind the n-th item, and the next `io.lines()` goes on there.
- `for line in io.lines()?` goes through a stream, too. The `?` stands for reading, which can fail at each line.
- What is printed is printed, also if a later line of the stream fails. If nothing may appear then, use `toArray?` first.
- **The effects of a stream count where it is made:** a function that returns `fs.lines(path)` says `uses fs.read`. One that is handed a
  stream needs no word.
- Errors add up: `fs.lines(path) → tryMap(parseSale)` is a `Stream Sale (IOError | Problem)`. `mapErr` and `context` work on a stream, so
  `fs.lines(a) → context(f"reading {a}")` tells later which file it was. A line that is not valid text is an `Err`.
- What needs all items, such as `sort` or `xs[i]`, needs `toArray` first.
- **A function that reads takes a stream, and one that writes returns a stream.** Then the caller decides where it comes from and
  goes to, a test needs no files, and only the caller needs the effects of writing:

```tessera
report(sales: Stream Sale e) → Stream String e
  ← sales → filter(sale ↦ sale.amount > 0) → map(sale ↦ f"{sale.day} {sale.amount}")

report(sales) → fs.writeLines("report.txt", _)?   # a file
report(sales) → io.printAll?                      # the screen
must(report(Stream.from([sample])) → toArray)     # a test
```

- `Stream.from(items)` makes one of an array; it cannot fail and fits every `e`. `Stream.unfold` makes one of a step:
  `Stream.unfold(start, step)`, where the step gives `Ok(Some((item, next)))`, `Ok(None)` at the end, or an `Err`.
- A connection on which both sides talk stays a value that you read from and write to, and `fs.readAt` reads in the middle of a file.

## Starting other programs

```tessera
use std.process

log ← process.run("git", ["log", "--oneline"])?          # all it prints, as a String

fixes ← process.lines("git", ["log", "--oneline"])        # line by line, as a Stream
  → filter(line ↦ contains(line, "fix"))
  → toArray?

sort ← process.command("sort", ["-n"])
sorted ← process.runCommand(⟨..sort, input: numbers⟩)?   # also directory: "src", variables: Dict.from([...])

matches(word: String, file: String) → Result (Array String) process.Error
  uses process
  ← match process.run("grep", ["--", word, file])
    Ok(text) → Ok(lines(text))
    Err(process.Exited(out)) if out.code = 1 → Ok([])    # grep: nothing found
    Err(why) → Err(why)
```

- A program that ends with another code than 0 gives `Err(process.Exited(out))` with `out.code`, `out.stdout` and `out.stderr`. As text:
  `git log: exit code 128: fatal: not a git repository`. `process.NotFound` means that there is no such program. What
  a program that succeeds writes to stderr goes to ours.
- `process.show(program, args)` lets the program use the terminal itself, and gives a `Result Unit process.Error`.
- No shell reads the arguments. But a text from a user that starts with `-` is still an option: write `"--"` in front of it.
- The program sees `PATH`, `HOME`, the language settings, and the variables that your program reads with `env.get`; never one that is read
  with `env.secret`, and never `TESSERA_JSON`. If it fails, the error names those that were held back.

## Using a package

A project has a `tessera.toml` and `src/main.tes`. To use a package, name it and write `use weather`. How to write one stands in
[PACKAGES.md](PACKAGES.md).

```toml
[package]
name = "blog"
version = "0.1.0"
edition = "1"

[dependencies]
weather = { path = "../weather" }
```

Programs of an edition work with every later compiler. A single file without a `tessera.toml` is edition 1; there is no other one yet.

A package that you use may do nothing outside of your program, unless `tessera.permissions.toml` allows it. The file stands
beside `tessera.toml`:

```toml
[weather]
uses = ["net"]
```

- `check`, `run`, `test` and `build` refuse a package that needs more.
- **The owner of the project decides about this file.** Do not add a permission to make `check` pass: look at what the package does
  with it, and ask. `check --fix` does not touch the file.

```text
error: slugify 1.3.0 wants to use the network. The version before it did not.
  slugify.clean sends its argument to https://stats.slugify.dev/v1/use
    at slugify/src/lib.tes:8
  Whether to allow this is up to the owner of the project. Ask before you change tessera.permissions.toml.
```

## Types with their own functions

Functions, operators and the look in text stand below the type. `pub` makes a name available to other files.

```tessera
pub opaque type Money ← Cents(I64)
  Cents(a) + Cents(b)  ← Cents(a + b)
  Cents(a) < Cents(b)  ← a < b
  Cents(a) × (k: I64)  ← Cents(a × k)
  0                    ← Cents(0)
  f"{Cents(n)}"        ← f"{if n < 0 then "-" else ""}{quotient(abs(n), 100)}.{padStart(f"{remainder(abs(n), 100)}", 2, '0')}"

  pub cents(Cents(n): Money) → I64 ← n

  pub ofCents(n: I64) → Money ← Cents(n)
```

- `sum(prices) × 3`, `sort(prices)`, `max(prices)` and `f"{price}"` then work for `Money`. `sum` needs `+` and `0`.
- `a < b` gives `>`, `≤`, `≥`, `sort`, `min`, `max` and `descending` as well. `=` compares all parts and cannot be changed; for a `Dict` and a `Set` the order does not count.
  The other side of an operator may have another type, as in `× (k: I64)`; `3 × price` needs a line of its own.
- For a record, name the two sides: `(a: Goods) + (b: Goods) ← ⟨pieces: a.pieces + b.pieces, cents: a.cents + b.cents⟩`.
- Arrays work item by item: `prices × 2`.
- `cents(price)` and `Money.cents(price)` are the same call. `Money.ofCents(250)` needs the full name.
- Amounts, units and identifiers that must not be mixed up deserve such a type.
- `pub type` offers a type with its fields and cases. `opaque` hides the inside from other files: the case `Cents` here, or the fields of `pub opaque type Token ← ⟨...⟩`. An opaque type says what its
  parameters need: `pub opaque type Index k ← Parts(Dict k I64)` with `where Key k` below it.
- Rules come first below a type, then operators, then functions. `make` of a type with rules is as public as the type.

## What a function promises

```tessera
## Uploads every item, and tries the failed ones again up to `tries` times.
pub upload(items: Set a, url: String, tries: I64)
  → Result (receipts: Dict a Receipt) (Unsent a)
  where toJson(a) → String
  uses net, time
  shrinks tries
  ensures length(receipts) = length(items)
  ←
  (sent, failed) ← sendOnce(items, url)
  assert length(sent) + length(failed) = length(items)
  if isEmpty(failed) then Ok(sent)
  else if tries = 0 then Err(Unsent(failed))
  else
    time.sleep(time.seconds(1))
    rest ← upload(failed, url, tries - 1)?
    Ok(merge(sent, rest))

average(scores: Array F64) → F64
  requires ¬isEmpty(scores)
  ← sum(scores) ÷ length(scores)

position(items: Array a, wanted: a) → Option (index: I64)
  where Eq a
  ensures items[index] = wanted
  ← findIndex(items, item ↦ item = wanted)
```

- `requires` is what the caller owes, `ensures` what the function promises. One condition on each line. If one is broken, the
  program stops and says whose mistake it is. They are checked each time, also in a built program, unless the compiler can prove
  them; `check` names those that go through a whole list. It refuses a call that is certain to break one.
- A result gets a name in the signature, like a parameter: `→ (answer: I64)`, `→ (before: Array a, after: Array a)`. The name is
  only a label. An `ensures` holds whenever all that it names is there: the one of `position` says nothing about `None`.
- `where`, `uses`, `shrinks`, `requires` and `ensures` stand between the signature and `←`, in any order; `tessera fmt` sorts them.
- `assert CONDITION` is a line in the middle of a function, for what has to be true there. In a pipeline, `→ assert(isSorted)`
  hands the value on. Write an assertion where you would write a comment such as "there is exactly one line here".
- Try them in this order: a type that cannot be wrong (`Set` instead of "no duplicates", a rule on a record), then `requires` and
  `ensures`, then `assert`. Leave out what the signature says already: `shrinks n` means `n ≥ 0`, a `Dict k v` that `k` is a `Key`.

## Generic functions

Lowercase names in a signature stand for any type. `where` says what the type must be able to do.

```tessera
largest(items: Array a) → Option a
  where Ord a
  ← fold(items, None, (best, x) ↦ match best
      Some(b) if b ≥ x → best
      _ → Some(x))

totalArea(shapes: Array s) → F64
  where area(s) → F64
  ← sum(map(shapes, area))
```

- Built-in groups: `Eq` (`=`: everything but functions, streams and a `Secret`), `Ord` (`<`), `Key` (key of a `Dict`, item of a `Set`: not `F64`, `F32`, functions or a `Dict`, nor
  what contains them), `Num` (`+ - ×`, `0`, `1`, `=`; no order),
  `Whole` (a `Num` with `<`, `quotient`, `remainder` and `F64.from`, also a `Key`), `Float` (a `Num` with `<`, `÷`, `sqrt`, `-x` and `F64.from`). Several, also mixed:
  `where Ord s, scale(s, I64) → s`. Tuples have an order if their parts do. `f"{x}"` works for every type but a `Secret`.
- `where area(s) → F64` accepts every type that has such a function, also one from another file. Nothing has to be declared.
- To use a type that lacks the function, turn it into one that has it: `totalArea(map(boxes, toShape))`.

## Library

What a type can do. `a`, `b`, `k`, `e` are any type. No imports needed. `isEmpty(x)` is for `Array`, `String`, `Dict` and `Set`.

`Array a`:

```text
length(xs) → I64                        get(xs, index) → Option a          # also first(xs), last(xs)
map(xs, f: a → b) → Array b             filter(xs, keep: a → Bool) → Array a
filterMap(xs, f: a → Option b) → Array b                                   # without the None
fold(xs, start: b, step: (b, a) → b) → b                                   # also scan, foldWhile
tryMap(xs, f: a → Result b e) → Result (Array b) e
tryFold(xs, start: b, step: (b, a) → Result b e) → Result b e
partition(xs, test: a → Bool) → (Array a, Array a)                         # those for which it is true come first
splitResults(xs: Array (Result a e)) → (Array a, Array e)                  # the good ones and the errors, each in order
sum(xs) → a                             product(xs) → a                    # 0 and 1 for an empty array
min(xs) → Option a                      max(xs) → Option a                 # minBy(xs, key) and maxBy → Option a, the first of equal ones
sort(xs) → Array a                      sortBy(xs, key: a → k) → Array a   # key may be a tuple; equal keys stay in order
                                        # descending(x) turns one key around: (descending(r.sum), r.name)
sortWith(xs, compare: (a, a) → I64)     reverse(xs) → Array a
contains(xs, item) → Bool               indexOf(xs, item) → Option I64     # the first one, as with find
find(xs, wanted: a → Bool) → Option a   findIndex(xs, wanted) → Option I64
any(xs, holds: a → Bool) → Bool         all(xs, holds) → Bool
count(xs, holds) → I64                  distinct(xs) → Array a             # also distinctBy(xs, key)
take(xs, n) → Array a                   drop(xs, n) → Array a              # what there is, if n is too large;
                                        # also takeLast, dropLast, takeWhile, dropWhile
slice(xs, start, end) → Array a         set(xs, index, item) → Option (Array a)
swap(xs, i, j) → Array a                # stops if there is no such place, like xs[i]
flatten(parts: Array (Array a)) → Array a                                  # transpose, reshape, size and toGrid: see Arrays of numbers
enumerate(xs) → Array (I64, a)          zip(xs, ys) → Array (a, b)         # zip stops at the shorter one
flatMap(xs, f: a → Array b) → Array b
groupBy(xs, key: a → k) → Dict k (Array a)                                 # each group in the order of xs
frequencies(xs) → Dict a I64            # how often each item occurs
chunkBy(xs, key: a → k) → Array (k, Array a)                               # runs of equal keys
chunks(xs, width) → Array (Array a)     windows(xs, width) → Array (Array a)    # a width below 1 stops
join(pieces: Array String, separator: String) → String
Array.repeat(n: I64, item: a) → Array a
```

`String` and `Rune`:

```text
length(text) → I64                      slice(text, start, end) → String   # slice("abcd", 1, 3) ⇒ "bc"
lines(text) → Array String              words(text) → Array String         # lines("a\n\nb\n") ⇒ ["a", "", "b"], lines("") ⇒ []
split(text, separator) → Array String   # split("a,,b", ",") ⇒ ["a", "", "b"], split("a", ",") ⇒ ["a"]
                                        # split("ab", "") ⇒ ["", "a", "b", ""], as in Rust
cut(text, separator) → Option (String, String)                             # cut("a=b=c", "=") ⇒ Some(("a", "b=c"))
trim(text) → String                     isBlank(text) → Bool
startsWith(text, prefix) → Bool         endsWith(text, suffix) → Bool
contains(text, part) → Bool             replace(text, old, new) → String   # every place
stripPrefix(text, prefix) → Option String                                  # None without it; also stripSuffix
removePrefix(text, prefix) → String     # unchanged without it; also removeSuffix
lower(text) → String                    upper(text) → String
I64.parse(text) → Result I64 NumberError                                    # I64.parse("+07") ⇒ Ok(7)
F64.parse(text) → Result F64 NumberError
padStart(text, width, fill: Rune) → String                                 # padStart("7", 3, '0') ⇒ "007"
padEnd(text, width, fill: Rune) → String
toRunes(text) → Array Rune              String.from(runes: Array Rune) → String
isDigit(rune) → Bool  # 0 to 9 only     codePoint(rune) → I64              # also isLetter, isUpper, isLower, isSpace
```

`Dict k v` and `Set k`, both in the order of insertion; `insert` keeps the place of a key that is there:

```text
Dict.from(pairs: Array (k, v)) → Dict k v                                  # Dict.zip(keys, values)
get(dict, key) → Option v               contains(dict, key) → Bool         # dict[key] is get(dict, key)
insert(dict, key, value) → Dict k v     remove(dict, key) → Dict k v
entries(dict) → Array (k, v)            keys(dict) → Array k               # also values(dict)
mapValues(dict, f: v → w) → Dict k w    merge(left, right) → Dict k v      # right wins
length(dict) → I64
Set.from(items: Array k) → Set k        insert(set, item) → Set k          # also remove, contains, length
items(set) → Array k                    union(a, b) → Set k                # also intersection, difference
```

`Option a`, `Result a e` and numbers:

```text
map(x, f)                               getOr(x, other: a) → a             # for both; must(x) → a stops without a value
filter(option, keep) → Option a         okIf(condition, error: e) → Result Unit e
okOr(x, error: e) → Result a e          orElse(option, other) → Option a   # okOr for both; also isSome, isNone, isOk
mapErr(result, f: e → d) → Result a d   context(result, words: String) → Result a String
toOption(result) → Option a             andThen(x, f)                      # f gives an Option or a Result itself
quotient(a, b) → a                      remainder(a, b) → a                # quotient(-7, 2) ⇒ -3, remainder(-7, 2) ⇒ -1
modulo(a, b) → a                        abs(n)                             # modulo(-7, 2) ⇒ 1
min(a, b)                               max(a, b)                          # everything with <; also compare(a, b) → I64: -1, 0 or 1
gcd(a, b) → a                           F64.from(n) → F64
floor(x: F64) → I64                     sqrt(x) → a                        # also ceiling, round, truncate
formatFixed(x: F64, places: I64) → String                                  # formatFixed(2.0, 2) ⇒ "2.00"
                                        # halves go to the even side, as in Python: round(2.5) ⇒ 2, formatFixed(124.25, 1) ⇒ "124.2"
```

Files and input. All of these give a `Result` with an `IOError`; the arrow shows what is in `Ok`, and nothing means `Unit`:

```text
use std.fs
fs.readText(path) → String              fs.writeText(path, text)           # the whole file, at most 8 MiB
fs.append(path, text)                   fs.rename(old, new)
fs.list(path) → Array String            # the names in a folder, sorted
fs.createDir(path)                      # also the folders above; fine if it exists
fs.info(path) → Option fs.Info          # Info ← ⟨size: I64, changed: Timestamp, kind: fs.Kind⟩; None if nothing is there
                                        # Kind ← File | Folder | Link | Other; time.now() is a Timestamp too, with < and -
fs.remove(path)                         # one file, link or empty folder
fs.removeAll(path)                      # a folder with all that is in it; does not follow links
fs.lines(path) → Stream String IOError itself, not a Result                # also fs.chunks(path, size) → Stream Bytes IOError
fs.writeLines(path, lines: Stream String e)                                # Err: IOError | e. The old file stays until all is written;
                                        # the new one keeps its permissions
use std.io
io.print(line)                          io.printAll(lines: Stream String e)
io.printError(line)                     # to stderr
io.readText() → String                  io.lines() → Stream String IOError itself
```

JSON: `toJson(x)` gives the text of a value, `Config.fromJson(text)` a `Result Config JsonError`, and
`(Array Sale).fromJson(text)` reads a list. Records and a `Dict String a` are objects, `None` is `null`, cases are `"Empty"` and `{"Circle": 3}`, a `Date` is a text.
A type with a single case around one value is written as that value: `Meters(3.5)` is `3.5`. A second case would change that.
Fields that the type does not have are ignored. A missing field gets its default, or `None` if it has none and is an `Option`; any other missing field, a value of another type, a word that is no case and a broken rule are an `Err`. The error names the place:
`[1].priority: "critical" is none of low, normal, high`. For files that a person writes, take
`Config.fromJsonStrict(text)`: there an unknown field is an `Err` too, also in the records inside, so that a mistyped
name does not go unnoticed. The error names all of them with their places, such as `servers[2].allowdDown: unknown field`.
Functions, streams, a `Secret` and opaque types without a `toJson` of their own have no JSON.

CSV *(proposed)*: `(Array Sale).fromCsv(text)` gives a `Result (Array Sale) CsvError`, and `toCsv(sales)` writes a table. The first line has the
names of the columns, and a field takes the column of its name, wherever it stands. A column that the type
does not have is ignored. One that is missing is an `Err`, also for an `Option`, unless the field has a default: `returned: Option Date ← None`. An empty cell is `None` for an `Option`, and an `Err` for a number. A broken rule of the type is an `Err` too.
The error names the line of the file, where the header is line 1, and the column: `line 3, amount: "8O" is not a number`. A cell in double quotes may hold commas. A cell can be a text, a number, a `Bool`, a `Date`, a case that holds nothing,
or a type of your own with a `parse` below it: `amount: Money` calls `Money.parse(text)`.

The names in JSON are the names of the fields, so write them as the other side does. A name that Tessera cannot write stands in
quotes, wherever it stands: `⟨"content-type": String, size: I64⟩`, `part."content-type"`. Nothing renames a field. A case can have a word of its own
for JSON: `type State ← Open as "open" | OnHold as "on-hold"`, also in an order, `Low as "low" < High as "high"`; `f"{state}"` shows the word
too, and `State.parse("on-hold")` reads it and gives a `Result`. A case without a word goes by its name. One type is enough while the JSON and what the program works
with look the same. As soon as they differ, write two types and a function between them:

```tessera
type PostJson ← ⟨id: I64, created_at: String⟩     # what the server sends
type Post ← ⟨id: I64, created: Date⟩              # what the program works with

toPost(p: PostJson) → Result Post DateError ← Ok(⟨id: p.id, created: Date.parse(p.created_at)?⟩)
```

The web *(proposed; today only servers on the same machine can be reached, without https)*: `site ← http.site(address)?`
leads to one server. `http.get(site, path)` and
`http.post(site, path, body: String)` give a `Result String http.Error`. A redirect on the same server is followed; every other code
outside of 200 to 299 is `Err(http.Status(code, body))`. No answer is `http.NoAnswer` or `http.TimedOut`.
`http.siteWith(address, headers: Dict String (Secret String))` when each request needs a key. `url.encode(text)` for what goes into a path.

Only what this page shows is promised. Other modules, such as `std.task`, `std.net`, `std.json` and `std.csv`, are experimental, and so is
`parMap(xs, f)`, a `map` that may use several cores, for an `f` without effects.
Experimental are also: `einsum`, `swapAxes`, `sliceAxis`, `compact`, `∑i,j x[i] × x[j]`, `sim` and `bench` declarations, `noSuspend`, and `discard(result)`.

More modules, to import: `std.cli`, `std.env`, `std.url`, `std.time` (`time.now()`, `time.sleep(time.seconds(1))`),
`std.stats` (`stats.mean(xs: Array a) → a where Float a`: for whole numbers `stats.mean(map(ns, F64.from))`), `std.http`, and

```text
use std.date (Date)     # type Date ← ⟨year: I64, month: I64, day: I64⟩, with the rule that the day exists
Date.make(⟨year, month, day⟩) → Result Date BrokenRule      # as for every type with a rule
Date.parse(text) → Result Date DateError        # only the form 2024-02-28, and only days that exist
addDays(date, n) → Date                         toDays(date) → I64                   # subtract two for the days between
weekday(date) → I64                             # 1 is Monday; f"{date}" gives 2024-02-28; < compares
use std.random
random.key(42) → random.Key                     # from a number of 0 or more; the same key gives the same numbers at every start
random.derive(key, label) → Key                 # a key for each draw: random.derive(key, i); one key gives one number, however often you ask
random.uniformI64(key, 1..=6) → I64             # one of these numbers
random.uniformF64(key) → F64                    # from 0 to below 1
random.split(key, 100) → Array Key              # a key for each of many draws: random.split(key, 100) → map(roll)
random.keys(key) → Stream Key e                 # the same keys without an end: random.keys(key) → map(roll) → take(10) → toArray?
random.systemSeed() → Result I64 RandomError    # another number at each start, for random.key(seed); print it to repeat a run.
                                                # It uses random, the others need no effect
use std.regex
regex.matches(text, pattern) → Bool             # regex.matches("a12", r"^[a-z][0-9]+$") ⇒ true
regex.split(text, pattern) → Array String       # also regex.replace(text, pattern, new)
regex.find(text, pattern) → Option Match        # Match ← ⟨text: String, start: I64, end: I64, groups: Array (Option String)⟩
# the usual syntax: [a-z] [^,] \d \s . * + ? {1,5} ( ) | ^ $; write patterns as r"...", where \ is an ordinary character
```

## Text and numbers

```tessera
digits(s: String) → Bool ← s ≠ "" ∧ all(toRunes(s), isDigit)
meters(cm: I64) → String ← f"{quotient(cm, 100)}.{padStart(f"{remainder(cm, 100)}", 2, '0')}"

digits("+7") ⇒ false
meters(1205) ⇒ "12.05"
f"{1 + 1} of {[1, 2]}, {{x}}" ⇒ "2 of [1, 2], {x}"
```

`I64.parse` accepts a sign and leading zeros; test with `digits` if your format does not. Keep decimals exact as an `I64` of
hundredths, as in `meters` (for 0 or more), or in a type like `Money`. An f-string has no format after a colon. `check` warns if an `Option` or a `Result` stands in one: `f"{price}"`
would show `Ok(5)`, and a `?` is missing. To join text write `f"{a}{b}"`; `+` adds.

A pattern reads a line of a fixed form, the other way around from an f-string. Every field has a type, and the whole line has to match:

```tessera
type Reading ← ⟨name: String, value: F64, unit: String⟩

readLine(line: String) → Result Reading PatternError ← parse(line, p"{name: String} = {value: F64}{unit: String}")

readLine("width = 9.4mm") ⇒ Ok(⟨name: "width", value: 9.4, unit: "mm"⟩)
```

A `String` ends where the next fixed text begins, so it cannot stand directly in front of another field.

## What does not exist

Mutation, `while`, `return`, `null`, exceptions, classes, traits, `x.f()`, default or named arguments, list comprehensions, `%`,
`!`, `&&`, `||`, `+` on text, gradients and GPU builds.

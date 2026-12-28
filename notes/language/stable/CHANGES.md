# From today's Tessera to the stable one

Decided by Bob between 2026-12-24 and 2026-12-26. [WRITING.md](WRITING.md) shows the result as one language, and
[PACKAGES.md](PACKAGES.md) what the authors of packages need besides; this page shows each
change beside what it replaces. The bones hold the reasons, the evidence and the open details. Where a bone and `WRITING.md`
differ, `WRITING.md` counts. *(proposed)* marks what is not decided.

**Stable** means that programs written today keep working. So what breaks programs comes before; what only adds can come later.
It means forever: every later compiler reads every edition, and packages of different editions work together. An edition can only
change notation, names and what is refused. A package names its edition in `tessera.toml`. A single file that names none is edition 1,
also when there are newer ones; those stand on its first line, as in `edition 2` (`bn-3lbhj`).
Not promised (`bn-3lbhj`): the wording of messages, speed, size, and what is marked experimental. `--json` may get more fields.

Column **Tool**: `yes` if `tessera migrate` can rewrite it, `types` if it has to know types for that, `hand` if a person or an
agent has to decide. Programs inside Rust tests need the same rewrite. Three numbers in a row are places in `.tes` files, in Rust strings and in
pages, counted on 2026-12-27.

Programs in `notes/investigations` are left alone, since they are records of what was run. A tag names the last commit whose compiler runs them.

## Order

1. Removals that stand alone.
2. One array type in the compiler, with today's names (`bn-1xn3u`).
3. One rewrite of all programs: every row marked 3 below lands together, so that programs change once.
4. The rest that breaks programs.
5. Later: only adds.

## 1. Removed

| Today | Instead | Bone | Tool |
|---|---|---|---|
| `⍖ ⍏ ⧻ ⊕ ↑ ∏` | `sort`, `take`, `product` | `bn-ym6f9` | hand (1 file) |
| `where(test, a, b)` | `if test then a else b` | `bn-ym6f9` | yes |
| `mean ← sum ÷ length` | `mean(xs) ← sum(xs) ÷ length(xs)` | `bn-ym6f9` | yes |
| `Nominal x` in a signature | a plain type parameter | `bn-ym6f9` | yes |
| `std.origin`, and `std.table` built on it | `std.table` on ordinary rows | `bn-33fgt` | hand |
| Gradients, AdamW, sessions, CUDA and cuBLAS builds | nothing until after stable | `bn-8kkh6` | - |
| `tessera review`, `tessera assurance` | pull requests; `tessera spec --adequacy` | `bn-eiu8x` | - |
| `positive`, `keysByCount`, `windowSum`, `lagDiff` and others as built-ins; specs such as `ensures result smallest-of input` | library functions, ordinary conditions | `bn-sc7ef`, after step 2 | hand |

## 3. The one rewrite

### Types

| Today | New | Bone | Tool |
|---|---|---|---|
| `Seq Int` | `Array I64` | `bn-ne9o6` | yes |
| `Vec Int n`, `Vec Int 3` | `Array I64 [n]`, `Array I64 [3]` | `bn-ne9o6` | yes |
| `Matrix F64 m n` | `Array F64 [m, n]` | `bn-ne9o6` | yes |
| `sum(grid)` adds all numbers; `x → sumAxis 1` | refused; `sum(flatten(grid))`, `map(grid, sum)`, `map(transpose(grid), sum)` | `bn-3ofmy` | types |
| `a + b` repeats an axis of length 1, or a missing one, to fit | refused; `map(a, row ↦ row + b)` | `bn-3ofmy` | types |
| `einsum`, `swapAxes`, `sliceAxis`, `compact` | the same, experimental | `bn-3ofmy` | - |
| `Seq Seq Int` | `Array (Array I64)`: brackets around what is longer than a word | `bn-3ofmy` | yes |
| `Box[a]`, `Box[Int]` | `Box a`, `Box I64` | `bn-1o23v` | yes |
| `type sighting ← ...` | `type Sighting ← ...` | `bn-2x50s` | yes |
| `Map String Int` | `Dict String I64` | `bn-2ue95` | yes |
| `Seq (Type a)` | `Array a` | `bn-2x50s` | yes |
| `(Int × Int → Int)` | `(I64, I64) → I64` | `bn-x3gaf` | yes |
| `((Int, Int) → Int)`: one pair | `((I64, I64)) → I64` | `bn-x3gaf` | yes, **before** the new meaning applies |
| `Int[1..9]`, pattern `1..9` | `I64[1..=9]`, `1..=9`: the 9 is included today | `bn-371qq` | yes |
| `toInt[1..9](n)`, which stops if `n` does not fit | compare first: `if 1 ≤ n ≤ 9 then f(n) else ...`; or `Digit.from(n)`, an `Option`, with `type Digit ← I64[1..=9]` | `bn-bo8jt` | hand |
| `ErrorSet (A, B)` | `(A \| B)`, also with `IOError` and `String` | `bn-jpuv9` | yes |
| A record type is a name for its fields | a type of its own | `bn-215o2` | types |
| Any record can be a `Date` | rules on types: `requires day ≤ daysIn(year, month)` | `bn-10svn` | types |
| Lengths that may differ are compared while running, or refused | refused unless known to be equal | `bn-3ofmy` | types |
| `assert` as a name | reserved | `bn-3756p` | yes |
| `is` and `with` as names (in one file) | reserved, for `x is Some(n)`; `with` has no use yet | `bn-307gc` | yes |

### Signatures

| Today | New | Bone | Tool |
|---|---|---|---|
| `f(x) : Int → Int ← ...` | `f(x: I64) → I64 ← ...` | `bn-3n4cj` | yes |
| `sum xs`, `→ take 3` | `sum(xs)`, `→ take(3)` | `bn-3n4cj` | yes |
| Nothing says what `Type a` must support | `where Num a, Ord a` | `bn-18awq` | types |
| `effects` block, optional | `uses fs.read, stdout`; without it none. `fs` stands for `fs.read`, `fs.write` and `fs.remove` from the start | `bn-1zn8z` | types (`check --fix`) |
| `spec` with `requires`, `ensures` below it | the same without `spec` | `bn-21wah` | yes |
| `ensures result > 0` | `→ (answer: I64)` and `ensures answer > 0` | `bn-21wah` | yes, a name to improve by hand |

### Records and cases

| Today | New | Bone | Tool |
|---|---|---|---|
| `Some(limit)` in a `match`, where `limit` already has a value, binds a new name | refused; `Some(n) if n = limit` | `bn-2kx4x` | hand |
| `⟨a: 1 ∥ b: 2⟩` in a program; what programs print changes in part 4 | `⟨a: 1, b: 2⟩` | `bn-s4qvz` | yes |
| `⟨row ∥ a: 3⟩` | `⟨..row, a: 3⟩` | `bn-s4qvz` | yes |

### Calls and names

| Today | New | Bone | Tool |
|---|---|---|---|
| `map(f, xs)`, `fold(step, start, xs)` | `map(xs, f)`, `fold(xs, start, step)` | `bn-21b91` | yes for the library |
| `x → f(a)` means `f(a, x)` | `f(x, a)` | `bn-21b91` | yes: for functions of one's own `x → f(a, _)` |
| Arguments are evaluated as they are written, left to right | the same. So where they change places and two of them can fail, another failure may come first (103 calls) | `bn-21b91` | - |
| `use std.text as text`, `text.splitOn(line, ",")` | `String.split(line, ",")`, no import | `bn-2ue95` | yes |
| `seq.contains(x, xs)`, `mapInsert(k, v, m)`, `mapSome(f, x)` | `Array.contains(xs, x)`, `Dict.insert(m, k, v)`, `Option.map(x, f)` | `bn-2ue95` | yes |
| `mapGet(k, m)` stops, `mapLookup(k, m)` gives an `Option` | `must(m[k])`, `m[k]`: the same as `Dict.get(m, k)`, always an `Option` | `bn-2ue95` | yes |
| `toF64(n)`, `toInt(byte)`, `fromRunes(runes)`; `text.parseInt(word)`, `text.parseF64(word)` | `F64.from(n)`, `I64.from(byte)`, `String.from(runes)`; `I64.parse(word)`, `F64.parse(word)` | `bn-spov8` | types |
| `random.uniformInt(key, 1, 7)`: without the 7 | `random.uniformI64(key, 1..=6)` | `bn-2fswb` | yes |
| `random.systemSeed()` gives a `Key` | a number, for `random.key(seed)` | `bn-2fswb` | hand |
| `mapFromEntries(pairs)` | `Dict.from(pairs)` | `bn-2ue95` | yes |
| `Cancelled` in `std.task` | `Canceled` | `bn-2ue95` | yes |
| `seq.zip(a, b)` gives a `Result`, with an `Err` for unequal lengths; `seq.zipShortest(a, b)` | `zip(a, b)` stops at the shorter one | `bn-2ue95` | hand (1 / 0 / 0); yes for `zipShortest` (5 / 0 / 0) |
| `seq.chunks(n, xs)` gives a `Result`, with an `Err` for a width below 1 | `chunks(xs, n)` gives the array; a width below 1 stops | `bn-2ue95` | hand (1 / 0 / 0) |
| `seq.windows(n, xs)` gives a `Result` in the same way | `windows(xs, n)` gives the array, as `chunks` does | `bn-2ue95` | hand (2 / 4 / 0) |
| The built-in `take 5` stops on an array that is shorter; `seq.take` gives what there is | `take(xs, 5)` gives what there is | `bn-2ue95` | types (53 / 309 / 43): a program that relies on the stop says so with `requires` or an `assert` |
| `stats.mean(ints)` and the like | `stats.mean(map(ints, F64.from))` | `bn-18awq` | types |
| `fs.readText`, `writeText`, `rename` stop; `tryReadText`, `tryWriteText`, `tryRename` give a `Result` | the plain names give a `Result`; `must(...)` stops | `bn-kqim4` | yes |
| `io.tryPrint`, `io.printOrFail` | `io.print`, `must(io.print(...))` | `bn-kqim4` | yes |
| `date.make(2026, 2, 28)` and `date.parseDate` give an `Option` | `Date.make(⟨year, month, day⟩)` and `Date.parse` give a `Result` | `bn-kqim4`, `bn-10svn` | types |
| `cli.args()` gives a `Result` of native texts | an `Array String`; `cli.rawArgs()` for the native ones | `bn-kqim4` | hand |
| `env.get(name)` gives a `Result` of an `Option` of a native text | an `Option String`; `env.rawGet(name)` for the native one | `bn-kqim4` | hand |
| `splitOn`, `joinWith`, `replaceAll` | `split`, `join`, `replace`; those with a limit get other names | `bn-2ue95` | yes, **before** the new meaning applies |
| `mapStream(f, s)`, `streamFrom(xs)`, `unfoldStream(step, start)`, `cancelStream(s)` | `Stream.tryMap(s, f)`, `Stream.from(xs)`, `Stream.unfold(start, step)`, `Stream.cancel(s)` | `bn-1phgp` | yes |
| `takeUpTo(10, s)` gives a list | `Stream.take(s, 10) → Stream.toArray`: `take` gives a stream | `bn-1phgp` | yes |
| `fs.streamFile(n, path)` | `fs.chunks(path, n)` | `bn-1phgp` | yes |
| `io.readText(limit)` | `io.readText()` | `bn-1phgp` | hand |
| `http.get(url, maxBytes)` gives `⟨status, body⟩` | `http.get(site, path)` gives the text, other codes are an `Err` *(proposed)* | `bn-4ihhe` | hand |
| `NotFound` of an `IOError` | `fs.NotFound`; a `match` on types of the library needs a line `_` | `bn-kqim4` | yes, `_` by hand |

New in the same step: a line may end between two parameters, as inside of all brackets (`bn-2v524`); `must(x)` (`bn-kqim4`), which can come
before; and `filterMap` (`bn-1nd9d`).

Only tidied, both forms work: `use std.fs as fs` becomes `use std.fs`.

## 4. The rest that breaks programs

| Today | New | Bone | Tool |
|---|---|---|---|
| A stop ends with 1, like a returned `Err` | a stop ends with 101; `Err(cli.exit(2, "..."))` chooses | `bn-2ju4x` | hand |
| Text that programs print: `Nothing()`, `⟨a: 1 ∥ b: 2⟩`, `entry returned Err("no such file")` | `Nothing`, `⟨a: 1, b: 2⟩`, `no such file` | `bn-2m4ee`, `bn-s4qvz`, `bn-2ju4x` | hand |
| `loopDecreasing(step, n)` carries one number | `loopDecreasing(start, size, step)` | `bn-3d9rp` | yes |
| `check` passes a loop that never shrinks | refused | `bn-3d9rp` | hand |
| `check` passes a call that is certain to break a `requires` | refused | `bn-39wcx` | hand |
| `Int`, of any size in `run` and of 64 bits in executables | `I64`, 64 bits everywhere; `Int` is refused with a hint | `bn-2ejx2` | yes |
| `sum` and `product` stop at a step that does not fit | only if the result does not fit | `bn-2ejx2` | - |
| Numbers past 64 bits in `run` | the program stops, until there is `BigInt` (section 5) | `bn-2ejx2` | hand |
| `run --json` prints the result in Tessera notation; arguments: `{"some": 5}`, `{"ok": 5}`, no cases of one's own | one JSON form for each type, in and out: `5`, `{"Ok": 5}`; extra fields are ignored | `bn-12vip` | hand |
| About 44 commands, none marked | `run`, `build`, `check`, `test`, `fmt` and `migrate` are promised, with exit codes and `--json`; the others are experimental | `bn-3lbhj` | - |
| `./tool --args --stdout --fs-root=. --read=a.csv -- a.csv`; `tessera run` with the same flags | `./tool a.csv`, `tessera run tool.tes -- a.csv`: what `main` uses is what it may do; no flags for it. File names count from the working folder, no longer from `--fs-root`. A program that does not use `args` refuses words; until the release, one that does refuses `--args`. Both end with exit code 1 | `bn-2lr1w` | hand |
| `./sum in.json`, `./sum` with bare numbers on stdin, `--json`, `--dims` and `--max-memory` for a built program | `./sum < in.json` with a JSON list, `TESSERA_JSON=1`; the last two only with `tessera run`. A `main(String) → String` reads and writes plain text | `bn-2lr1w` | hand |
| A package may do what the whole program may do | nothing, unless `tessera.permissions.toml` allows it. `[grants]` in `tessera.toml` is refused, with what to write instead | `bn-x8x8z` | hand |
| An imported name that is also built in is refused | the imported one counts, as do types and cases of one's own, so that new built-in names break nothing | `bn-1nd9d` | - |

Advice, breaks nothing: `None()` becomes `None` (`bn-2m4ee`), and `loopFuel(step, 9223372036854775807, x)` becomes a
`loopDecreasing` (`bn-3d9rp`).

## 5. Later: only adds

| New | Bone |
|---|---|
| `split(line, ",")` for `String.split(line, ",")`: the type of the first argument picks the function | `bn-1e8yb` |
| Functions, operators, text and zero below a type: `Cents(a) + Cents(b) ← ...` | `bn-27e3r`, `bn-3s6gg` |
| `where area(s) → F64`, `group Shape s` | `bn-1e8yb` |
| `_` as a gap outside pipelines | `bn-1e8yb` |
| `assert` in every function; `→ assert(test)` | `bn-3756p` |
| A print for debugging that is no effect | `bn-1zn8z` |
| `→ Result Config _`, filled in by `check --fix` | `bn-jpuv9` |
| `opaque` records | `bn-10svn` |
| `?` on an `Option` | `bn-1u0pv` |
| `shrinks n`: recursion on a number | `bn-1ws44` |
| `⟨place, value⟩` for `⟨place: place, value: value⟩` | `bn-12i2j` |
| Blocks inside brackets; text blocks | `bn-2v524` |
| `[..before, last]`; cases in parameters | `bn-3s6gg` |
| `descending`, `isEmpty`, `okIf`, `okOr` for a `Result` | `bn-1nd9d` |
| `tryMap` | `bn-6qd67` |
| Type and length parameters on every type; a rule on cases | `bn-1o23v`, `bn-10svn` |
| `Option` and `Result` written in Tessera | `bn-11jdw` |
| `U32`, `U64` | `bn-3jfeo` |
| `task.attempt` around work that stands alone, when a real server needs it | `bn-1q183` |
| Proofs that loops end; hints about weak specs | `bn-3d9rp`, `bn-1wzmq` |
| `http.site`: a package needs no permission for a server that it is handed | `bn-4ihhe` |
| `env.secret`, and a `Secret` in native programs | `bn-1pk81` |
| Text patterns: `parse(line, p"{name: String} = {x: I64}")` | `bn-14uc` |
| A replaced file keeps its permissions | `bn-djmo1` |
| Names of fields in quotes: `⟨"content-type": String⟩` | `bn-31sy4` |
| `fmt` writes `×`, `÷`, `=`, `≠`, `≤`, `≥` for `*`, `/`, `==`, `!=`, `<=`, `>=` | `bn-wxvb0` |
| Defaults for fields: `top: I64 ← 10`, and `⟨top: 2, ..⟩` to take the rest | `bn-1ldg4` |
| `x ∈ xs`, `x ∉ xs`, also `x in xs`: the same as `contains(xs, x)` | `bn-2ne5m` |
| `¬a` for `not a`; `fmt` writes `∧`, `∨` and `¬` for `and`, `or` and `not` | `bn-wxvb0` |
| `BigInt`, whole numbers of any size: `big × 2 + n`, `BigInt.from(a) × b` | `bn-2ejx2` |
| Comparing with a tolerance: `mean = 2.5 ± 0.01` | `bn-3daez` |
| `random.keys(key)`, a stream of keys without an end | `bn-2fswb` |
| A CSV table as rows of a type: `(Array Sale).fromCsv(text)`, `toCsv(sales)` *(proposed)* | `bn-3vt6k` |
| A pattern in a condition: `x is Some(n) and n > 3` | `bn-307gc` |
| `a // b` and `floorDiv(a, b)`: division that rounds down | `bn-3pkg2` |
| Old functions that say how to replace them, and `check --fix`: `pub replaced area(...)` | `bn-eafp9` |
| `Config.fromJsonStrict(text)` refuses unknown fields, for files that people write | `bn-b07mz` |
| `pub deprecated heavy(...)`: a note at each call, and nothing is rewritten | `bn-eafp9` |
| Cases with an order: `type Level ← Debug < Info < Warning` | `bn-12huc` |
| A word for a case, in JSON and in text: `Open as "open"`; `State.parse("open")` | `bn-1t92s` |
| Options of a command line from a type, with `--help`: `Command.fromArgs(cli.args())` *(proposed)* | `bn-34gfw` |
| `map`, `filter`, `fold` and the others on a `Stream`, `fs.lines`, `io.lines`; all of it in native programs | `bn-1u00k` |
| `fs.writeLines` and `io.printAll` for a stream; `fs.chunks`, `io.chunks`, `fs.readAt` | `bn-1u00k` |
| `fs.list`, `info`, `createDir`, `append`, `remove`, `removeAll`, and the effect `fs.remove` | `bn-2vzs0` |
| `process.run`, `process.lines` and `process.show`, to start other programs | `bn-2w82n` |
| `build --ts` and `build --python`: a file that calls the program | `bn-10v0t` |
| Packages with a WebAssembly sandbox inside *(an idea)* | `bn-3i3qu` |
| `tessera run` stops with a message before the memory of the machine is used up; no fixed limit | `bn-3k7ym` |

Until `split(line, ",")` is found by type, programs write `String.split(line, ",")` and `Option.map(x, f)`, and the guide shows these full names. The names for arrays that
need no import today, such as `map`, `filter`, `fold`, `length`, `sum` and `sort`, keep their short form from the start.

## How it was tried

Fifteen programs, 3,400 lines, written from this description alone by authors who had not seen the language and had no compiler:
`~/.cache/tessera-ready/next` and `bn-gd5v2`. An independent review of the first six found no line that broke the page, 30 places where
the page was silent, and one hole, which rules on types close. None of it has been compiled. The third round tried streams,
contracts, packages, secrets, files and starting programs, and a second review covered what was new (`round3` in the same place).
A sixth round, five programs with the signs, numbers, tables and a package of several files, found no use against the pages.
What was repaired after it has not been tried by anyone. The refusal of a package was tried
with twelve agents and a stand-in for `check` (`bn-x8x8z`).

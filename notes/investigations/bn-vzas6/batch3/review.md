# Review of the 24 ports

I ported nothing. I read every fix, ran every port's tests and `check --no-lean` (all pass), and reproduced each workaround with a small program.
Probe programs are in `scratch/p1.txt` to `p4.txt` and `scratch/w/`; the faithfulness runs are in `scratch/faith.py` and `scratch/f/`. `review.json` names the probe for each label.

## Counts

| Skips | Authors | Review |
|---|---|---|
| `effects` | 29 | 29 |
| `library` | 8 | 9 |
| `size` | 6 | 5 |
| `language` | 0 | 0 |
| Total | 43 | 43 |

| Workarounds | Large | Small | Total |
|---|---|---|---|
| Recorded by the authors | 8 | 21 | 29 |
| Of those, genuine | 8 | 17 | 25 |
| Genuine, added by me | 0 | 5 | 5 |
| **Genuine after review** | **8** | **22** | **30** |

Of the 30 genuine ones, 16 are `language` (5 large) and 14 are `library` (3 large).
I also added three avoidable ones, and moved four recorded ones out of `genuine`.
Five ports have no genuine workaround: tornado-5, fastapi-12, Mockito-2, JacksonDatabind-12 and JacksonDatabind-16.

## Labels I changed

- **tornado-9, skip:** `size` to `library`. `url_concat` is 38 lines, 15 of them docstring. What is missing is `urllib.parse`, about 410 lines.
- **Codec-1, Codec-2, fastapi-3, closing bracket:** not a workaround. The same tokens are written with two more spaces. The defect in `tessera fmt` is real; see below.
- **Codec-2, `seq.chunks` on Bytes:** avoidable. `seq.chunks(3, bytes.toSeq(waiting))` works, and the port rewritten with it passes.

I changed no cost.

### Added, not recorded by the authors

| Port | Wanted | Verdict | Kind | Cost |
|---|---|---|---|---|
| tornado-13, fastapi-3 | `mapValues` on a Map | genuine | library | small |
| Csv-4 (test helper) | `mapKeys` | genuine | library | small |
| Cli-1 | `?` or `andThen` on an Option | genuine | library | small |
| fastapi-11 | a recursive record type without a wrapping case | genuine | language | small |
| Lang-5 | the rest of a text; `seq.drop(4, str)` works | avoidable | library | large |
| Cli-2 (test helper) | `filterMap`; a map over a filter works | avoidable | library | large |
| Csv-6 | an inline condition instead of `putValue`; `if` works | avoidable | language | large |

## Ports with a genuine large workaround

Cli-3, Csv-6, Codec-1, Codec-4, Lang-6, Mockito-1, Mockito-3, fastapi-3: 8 of 24.

| Port | What | Caveat |
|---|---|---|
| Codec-1 | no text patterns | none |
| Lang-6 | no loop to a position | type and helper were not both needed; the skipping fold was |
| Cli-3 | `parseReal` refuses `.5` and `5.` | none |
| Mockito-1, Mockito-3 | a case cannot hold its own type | one finding: successive fixes of one method |
| Csv-6 | `requires` cannot read a field | large only because of one function of one line |
| fastapi-3 | no map on Option | only in a test helper, and a shorter helper exists |
| Codec-4 | no default parameters or overloads | weakest: upstream has five constructors too |

If you count Mockito once and leave out Csv-6, fastapi-3 and Codec-4, four separate findings remain.

## Recursion

- Tessera accepts the recursion in fastapi-3 and fastapi-11.
- Among the skips, fastapi-1, fastapi-5 and JacksonDatabind-11 are recursive, and JacksonDatabind-7 copies nested structures. None was skipped for that. A probe with the shape of fastapi-1 is accepted if each call takes a field or an item. It is refused if it calls itself on a value it has just built, as upstream does.
- Recursion on an Int position is refused (Lang-6).
- Recursion on `seq.drop(n, rest)` after `[first, ..rest]` is accepted and gives the right result. TYPES.md does not say so, and no author found it. It does not help Lang-6, because a recursive function cannot take a function.

## Faithfulness

All 24 ports are faithful. I ran more than 1,000 inputs of my own, with expected results from models I wrote from the source, and found no wrong answer.
No port leaves out the hard part without saying so. Some details:

- Codec-2 replaces the buffer by appending. The fix itself, no separator for empty output, is in the port.
- Mockito-1 keeps, on purpose, the wrong index that the Java still has after that fix.
- Lang-5 refuses letters outside ASCII that Java accepts. This is in `meta.json`.
- Csv-4, JacksonDatabind-12 and JacksonDatabind-16 port one to a few lines and say little about the language.
- fastapi-11's two test cases are the same input and both expect false. Cli-2's tests never set `stopAtNonOption`. My runs cover both.
- I found no important difference that is missing from `meta.json`.

## Error messages marked as unhelpful

I reproduced all of them.

| Message | Port | What is wrong |
|---|---|---|
| `expected an identifier (edition 1)` | Codec-1, Codec-2, fastapi-3 | Points at a closing `]` in column one, but does not say that it must be indented. A type may close there. |
| `expected an indented body below '←'` | Codec-2 | The body is there. The closing bracket is indented less than the items. |
| `unknown result field 'mapping'` | Csv-6 | It is a field of a parameter, not of a result. It does not say that a predicate can be called. |
| `no export 'Precondition' in …/test.tes` | Csv-6 | Does not say that the name is built in and needs no import. |
| `operation does not accept a product` | Lang-6 | Does not name the `if` or say that `match` works. |
| `pattern does not match subject type …` | tornado-13 | Does not say that every field must be named, or which are missing. |
| `unexpected ')'` | fastapi-3 | Does not say that a `match` cannot stand inside a call. |
| `lambda expects 1 arguments, got 0` | spacy-1 | `check` blames a correct lambda. `run` and `test` name the signature, but call the function type a "scalar type". |
| `startsWith: execution of module signatures and contracts is not supported yet` | spacy-1 | Blames the standard library for a missing signature in the user's file, while `test` passes. |
| `unguarded recursive type …; put a recursive payload behind Seq` | JacksonDatabind-17 | Clear, but without a line number. The Mockito author found the same message helpful. |
| `unknown name 'toOption'` | Cli-3 | Correct. It could suggest `match`. |

Two more that I met: for `f(a: Int = 0)`, `check` says `expected Vec ELEMENT LENGTH`. And `tessera fmt` turns the working files of Codec-1 and Codec-2 into files that do not parse.

One correction to the Codec log: it says that names work in both arms of an `if`. A parameter or a record update does, but a name bound to a new record does not (probe ifrec2).

## Gaps shared by two or more ports

| Gap | Ports |
|---|---|
| Operations on Option and Result: map, or-else, to Result, to Option, `?` | Cli-1, Cli-2, Cli-3, Csv-2, fastapi-3 |
| A type that holds itself without `Seq`, or a recursive record | Mockito-1, Mockito-3, JacksonDatabind-17, fastapi-11 |
| `mapValues`, `mapKeys` | tornado-13, fastapi-3, Csv-4 |
| `flatMap`, `findMap` | Mockito-1, Mockito-3, Lang-4 |
| A signature that returns a function | Lang-6, spacy-1 |
| One name for two things: a type like a built-in one, a case in two variants, a function with other parameters | Cli-1, Cli-2, fastapi-11, Codec-4 |
| Classes of characters or patterns in text | Codec-1, Lang-5 |
| Closing bracket in column one, and `fmt` (not counted as a workaround) | Codec-1, Codec-2, fastapi-3 |

## Did the accidental run affect Cli or Csv?

I see no sign of it. The author could have seen that Codec-1 passes and its test names. Neither the subject, the code nor the test names of the Cli and Csv ports resemble Codec-1, and their expected values follow from their own upstream tests. I cannot prove a negative from the files.

## What I am unsure of

- **The definition of large.** It counts any added function, so a helper of one line weighs as much as Codec-1's rule type. The caveats above matter more than the number 8.
- **fastapi-3 and Codec-4** could be called avoidable. I kept them because the missing feature is real and the alternative is a different design.
- **Closing brackets.** A literal reading of "Tessera refuses what was wanted" would make these three small genuine entries. No large count depends on it.
- **JacksonDatabind-8** could have been accepted with the modelling used in JacksonDatabind-17.
- **JacksonDatabind-6 and Codec-3** are close: the first also fails on size, and the second is only just too long.
- **Zero `language` skips** says little. Most skips are `effects`, so few hard pure functions were reached. No author attempted one and gave up; there is no `attempt.tes`.
- **My expected values** come from reading the source. I did not run upstream code, as instructed.

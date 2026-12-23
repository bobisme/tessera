# Review of the 24 ports and 43 skips

I ported none of these functions. I read the upstream code but did not run it. Every verdict on a workaround rests on a small program, on a changed copy of the port, or on the author's refused attempt run again. The programs are in `scratch/programs/`, and `review.json` names the one for each entry.

## Counts

| | Authors | Review |
|---|---|---|
| Examined / accepted / skipped | 67 / 24 / 43 | the same |
| Skips: `effects` | 20 | 20 |
| Skips: `size` | 17 | 17 (Closure-5 is doubtful) |
| Skips: `library` | 6 | 6 |
| Skips: `language` | 0 | 0 |
| Recorded workarounds | 37 | 30 genuine, 4 avoidable, 3 not a workaround |
| Unrecorded workarounds | – | 2 genuine, 2 not a workaround |
| Genuine, large | 12 recorded as large | 12: 9 library, 3 language |
| Genuine, small | 25 recorded as small | 20: 11 library, 9 language |
| Ports with a genuine large workaround | 9 | 9 |
| Ports with no genuine workaround | 7 with none recorded | 8 |
| Faithful ports | – | 24 of 24 |

## Changed labels

No skip reason and no cost changed. Seven recorded entries are no longer genuine workarounds.

| Port | Wanted | Verdict | Why |
|---|---|---|---|
| Karma-7 | `text.stripPrefix` | avoidable | `text.cut` with the pattern `Some(("", rest))` does the same; the port's 13 tests pass with it. |
| Hessian.js-1 | `written ← seq.concat([...])` | avoidable | The refusal is real, but `seq.concat` works directly in the record field, where the value is used once. |
| Hessian.js-5 | `seq.concat([bytes.fromSeq([code]), ...])` | avoidable | It works once the callers write `toByte(0x49)`; the port's 25 tests pass. |
| Eslint-4 | a case named `Set` | avoidable | Only a warning. `check` succeeds and the 15 tests pass. |
| Shields-2 | a literal on several lines in a test | not a workaround | A defect of the test command. |
| Mongoose-4 | a literal on several lines in a test | not a workaround | The same defect. |
| Shields-3 | a local function with parameters | not a workaround | A lambda bound to a name is the Tessera form, and just as long. |

Added, not recorded by the authors:

- **Hessian.js-1:** no function gives the keys of a map (genuine, library, small).
- **Hexo-4:** no function drops the last item (genuine, library, small).
- **Shields-2 and Shields-3:** test helpers that fill a record with `None`. I do not count these: a base value with an update is ordinary in typed languages.

## Ports with a genuine large workaround

| Port | What was added | Kind | Remark |
|---|---|---|---|
| Hexo-4 | `join` and `addName`, 19 lines | library | `std.path.join` does not normalize |
| Hessian.js-1 | `utf16` and `utf8`; `bigEndian` | library | |
| Hessian.js-5 | `bigEndian`; the test helper `encoded` | library; language | `bigEndian` is the same function as in Hessian.js-1 |
| Express-4 | `isIP`, `isOctet` | library | |
| Mongoose-11 | a type, `eachPath`, `nextPath` | language | recursion refused |
| Shields-3 | `firstText`, `nonEmpty`, `nonEmptyLink`; `toNumber` | library | |
| Shields-2 | `toNumber` | library | one function of 3 lines, repeated in Shields-3 |
| Karma-15 | `firstByPath` | library | one function with a one-line body |
| Pencilblue-5 | `noStyle` | language | one line, used only in tests |

The last three are large only because one small function was added. Without them, 6 ports remain. Mongoose-11 is the only port where the language, and not the library, forced a large change to the ported code itself.

## Skips

I read the fix for each of the 43 and found no `language` skip.

**Closure-5 is doubtful.** `isInlinableObject` has 102 lines with comments but 58 of code, or 77 with its small helpers. Hessian.js-1 was accepted with 81 lines of code (90 raw). By that count Closure-5 should have been tried. I wrote it in Tessera with node numbers in place of parent links, and my 6 cases pass, so it is not `language`. None of the four reasons fits well; I left it at `size`.

Closure-4 (`effects`) would also be `size`, with 118 lines of code.

## Recursion

| Function | Recursion | Accepted? |
|---|---|---|
| Eslint-3, Eslint-4, Closure-10 | over a syntax tree | yes |
| Hessian.js-3, 4, 7 (skipped) | `write` on nested values | yes, in a small model |
| Hessian.js-2, 6, 9 (skipped) | `read` on the remaining input | no; yes with an extra list that shrinks at each level |
| Pencilblue-2, Closure-2 (skipped) | over a navigation tree, over extended interfaces | yes, in small models |
| Mongoose-11 | through a table of schemas | no; yes with an extra list that shrinks at each level |
| Closure-10 | a function that calls itself and takes a predicate | no |
| Closure-10 | through a list of parts made by another function | no |

The Mongoose-11 form with a shrinking list passes all 15 of the port's tests. It still needs a type and two functions, so the cost would stay large.

## Faithfulness

All 24 ports pass their own tests, `check --no-lean` and `fmt --check`. I ran inputs of my own on each, with expected results worked out from the upstream source. All agreed except one in Hexo-5, where my expected value was wrong. No port leaves out the hard part of its function.

Not mentioned in `meta.json`, none of them wrong behavior:

- **Eslint-1 and Eslint-3:** the tests that belong to the fix (one for `Reflect`, three for templates and `+100`) are at the `Bug-N-test` tags, not at `Bug-N-fix`, and are not in the ports. I ran the `Reflect` case and two of the three; they pass.
- **Eslint-4:** a report does not contain the object node.
- **Closure-10:** element access, functions, regular expressions and `this` have no node type.

**The `fmt --check` accident.** I found no sign that it affected the Shields, Mongoose or Pencilblue ports. The command shows only file names, and those ports share no unusual code with the others. I cannot rule out more than the files show.

## Error messages and defects

Silent wrong answer:

- **Karma-9:** `p → regex.replace(pattern, "")` puts the text in the place of the replacement. All three are `String`, so `check` passes and the result is wrong. `std.text` has the same trap: `p → text.startsWith("ab")` is false for `"abc"`, and `p → text.removePrefix("ab")` gives `"ab"`.

Defects:

- **Shields-2, Mongoose-4:** a literal on several lines in a `test` block cannot see the module's names ("unknown binding One"). The line given is that of the next `assert`, not of the name. The same literal works on one line, in a function, and in a table row.
- **Mongoose-4:** `getOr(option.options, mapFromEntries([]))` passes `check`, and then the tests fail. In a smaller program `check` does report it.
- **Hessian.js-1:** a `seq.concat` of `Bytes` with calls in the list is refused when bound to a name ("expected sequence element Seq Never, got Bytes"), but accepted as a result or a field.
- **Found by me:** `check` refuses a file that has only `test` blocks ("expected a name, found ''"), which `test` runs.

Messages that do not lead to the fix, all reproduced:

| Port | Message | What is wrong with it |
|---|---|---|
| Hexo-5 | "needs a signature here" | The function has one. The cause is a default value for a parameter. `test` names the cause. |
| Karma-15 | "lambda expects 1 arguments, got 0" | Does not name `sortBy` or say that it takes a list of keys. |
| Shields-3 | "unknown name 'dataUri'" | Does not say that a local definition cannot have parameters. |
| Mongoose-4, Pencilblue-5 | "mapFromEntries does not accept Seq Never" | Does not say that an empty map needs a type, or how to give one. |
| Eslint-4 | "can call itself again without a smaller argument" | Hides the real error, "expected a pattern, got 'property'". |

## Gaps in two or more ports

| Gap | Ports |
|---|---|
| Keys or values of a map | Hessian.js-1, Mongoose-4, Mongoose-11 |
| Type of an empty map | Mongoose-4, Pencilblue-5 |
| Bytes from number literals, or an empty `Bytes` | Hessian.js-1, Hessian.js-5 |
| Writing integers as bytes | Hessian.js-1, Hessian.js-5 |
| Bitwise operations and shifts | Hessian.js-1, Hessian.js-5 |
| Words refused as names in patterns (`type`, `property`) | Mongoose-11, Eslint-4 |
| Recursion refused | Mongoose-11, Closure-10 |
| Dropping or replacing the last item | Hexo-4, Mongoose-3 |
| Lenient number parser | Shields-2, Shields-3 |
| Literal on several lines in a test (defect) | Shields-2, Mongoose-4 |

The two Hessian.js ports are from one file, and the two Shields ports repeat one method, so those pairs are not independent.

## Uncertainties

- **`toNumber` in Shields-2 and Shields-3 is the weakest genuine entry.** Part of it copies a JavaScript rule: blank text is 0. If it does not count, Shields-2 leaves the list of ports with a large workaround; Shields-3 stays because of `firstText`.
- **`firstText` in Shields-3** also copies a JavaScript rule, that empty text counts as missing.
- **Kind of the bitwise entries.** I counted them as library because functions would do. As operators they would be language.
- **Avoidable entries.** For Hessian.js-1 and Hessian.js-5 the refusals are real. I call them avoidable because a form as clear as the wanted one runs.
- **Skips for `size`.** I modeled only the recursion of the skipped functions, not the functions themselves, except Closure-5. A full port could still meet something I did not.
- **Faithfulness** was checked by reading and by a few inputs for each port, not against the original programs.

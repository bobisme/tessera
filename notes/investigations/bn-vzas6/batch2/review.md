# Independent review of the 24 ports and 64 skips

I read the upstream code after each fix, ran all ports and wrote inputs of my own. `review.json` has every verdict with its reason.

## Counts

| Skip reason | By the authors | After review |
| --- | --- | --- |
| size | 24 | 24 |
| effects | 19 | 19 |
| library | 19 | 18 |
| language | 2 | 3 |

| Workarounds | Recorded | Found by me |
| --- | --- | --- |
| genuine | 35 | 17 |
| avoidable | 4 | 1 |
| not a workaround | 1 | 1 |
| genuine, library, small | 4 | 3 |
| genuine, library, large | 5 | 0 |
| genuine, language, small | 20 | 14 |
| genuine, language, large | 6 | 0 |

Cost follows the brief literally and describes the code as written, also for avoidable entries. Four genuine entries are large only because they added a function that a shorter form does without: Chart-2 (range of the present values), Collections-1 (`empty`), Time-8 (`padded`) and keras-9 (`isSpace`).

## Labels I changed

- **JxPath-4, library to language.** The function concatenates the text of a tree. A variant can hold the tree; the recursion is refused.
- **ansible-6, `tryAll`: avoidable.** `tryFold` does it in one line.
- **Chart-7, match in a lambda: avoidable.** A test for `None` with `getOr` does it in one line.
- **keras-6, arithmetic on nested sequences: avoidable.** `stack(scores) × stack(m)` works and the result is accepted as a nested sequence.
- **Time-1, `tryEach`: avoidable.** A `for` with `?` in its body does it.
- **Collections-1, formatter: not a workaround.** It is a defect of `tessera fmt`, which I reproduced.

No cost label changed.

## Functions that need recursion

| Function | Reason | Without recursion |
| --- | --- | --- |
| JxPath-8, JxPath-10 `compute` | language | I wrote it: a list of pairs that expands one level per round until nothing changes. Two more functions, about twice the lines, a fuel number that means nothing, an `Err` arm that cannot happen, and no early exit. Clearly worse. |
| JxPath-4 `stringValue` | language (was library) | I wrote it: a list of nodes still to visit, each with its white-space setting. One more type and two more functions, about 20 lines instead of 10, and the same fuel number and dead arm. Clearly worse. |
| Gson-1 `getActualType`, Gson-16 and Gson-18 `resolve` | size | Not written. They return a rebuilt tree, so a work list must also hold half-built nodes and put the children back. Much worse than the two above. I would not accept it in review. |
| black-7 `maybe_make_parens_invisible_in_atom` | size | Follows one child, so a loop down the path would find the atoms. Rebuilding the changed tree is the harder part. |
| black-2 `Node.prefix` | size | Follows the first child only; a loop does it. |
| JxPath-13 `NamespaceResolver` | library | Follows one parent; a sequence of scopes does it with no loss. |
| JxPath-5 `compareNodePointers` | accepted | Follows one parent; the fold in the port is as clear as the original. |

So recursion along one link costs little, and recursion over a tree or nested collection costs much.

## Faithfulness

All 24 ports pass their own tests, `check --no-lean` reports no failure, and all give the results I worked out by hand from the original source for my own inputs (`scratch/own/`). I could not run the originals, because upstream code is data only. In keras-9 my first expected values were wrong, not the port; I traced those three inputs again line by line. None leaves out the hard part. Some narrow the function, and say so:

- Collections-1 replaces three fields by `Map`, so the switch that had the bug is gone.
- pandas-2 is mostly a model of a table around a five-line function.
- pandas-1 does not read the dtype of an array.
- JxPath-7 and JxPath-14 leave out node pointers and contexts. In JxPath-7 infinity counts as NaN, so `"-Infinity" < 1` differs from Java.

Two differences are not in `meta.json`: keras-9 fails if `sectionEnd` is beyond the text, where Python shortens the slice, and pandas-9 supports only intervals open on the left.

## Error messages that did not help

I reproduced these messages and agree with the authors that they do not help. Some come from my own experiments:

| Message | Real cause | What is wrong with it |
| --- | --- | --- |
| `expected at most one 'codec VERSION' line` | a type continued on a second line | Misleading: about something unrelated |
| `expected a name, found ')'` | a constructor passed to a function | Misleading: reads as a syntax error, and names nothing |
| `unknown name 'IllegalArgument'` | a type with one case needs `()` | Points at the use, not at the declaration |
| `unsupported or unknown scalar type 'Type'` | `Type` is reserved | The declaration and some signatures accept it |
| `unknown binding p`, `unknown name 'wins'` | a match with arms in a lambda | Blames the parameter |
| `expected data, got a function with missing arguments` | `(a, b) ↦` where one pair is passed | Does not mention `((a, b)) ↦` |
| `unexpected 'validate'` | a line that is only a call with `?` | Does not mention `_ ←`. In one variant it shows the internal name `tesMod0` |
| `mapFromEntries does not accept Seq Never` | an empty map without a type | Does not say that a type is missing or where to put it |
| `expected a pattern, got 'spec'` | reserved word | Does not say that it is reserved |
| `test graph exceeds its node budget` | too many assertions in one test | No number and no advice to split |
| `invalid extent '_'`, `expected Vec ELEMENT LENGTH`, `expected Real, got '[[[...'` | matrix or function parameters of `main` | No line or file. The last does not say which input form is expected |
| `lambda expects 2 arguments, got 0` | a function inside `Some` | Does not say that an option cannot hold a function |
| `unknown name 'mapLookup'` | missing import | For `last` the same error suggests the import; here it does not |
| `expected a symbol after Type` | the formatter removed a space | A defect of the formatter |

Milder: `unexpected '&'` (Gson-8, twice) points at the right character but does not say that there are no bit operations. `length requires a vector` and `unknown binding sumAxis` (keras-6) I did not reproduce in the same form. Two entries marked as not helpful had no message at all: a logic error in black-10, which is not a language problem, and a wrong result in pandas-2, which I did not reproduce.

One result needs care: `mean` from `std.stats` on a stacked matrix divides by the number of rows, so `[[1, 2]]` gives 3 and not 1.5, without a warning.

## What I am unsure of

- JxPath-4: the brief names XML as an example of `library`. I changed it because the function needs only the tree, not the library.
- ansible-3, JxPath-1, JxPath-12 and JxPath-13: the reasons are defensible, but the first and last could probably have been attempted, and the other two would be `size` if nodes were records.
- The four genuine entries that are large only by the literal definition.
- Chart-2 could be called avoidable, because sorting works in two lines.
- Constants written as `name()` are counted once for each port, also where only tests use them. A stricter reader would drop those.

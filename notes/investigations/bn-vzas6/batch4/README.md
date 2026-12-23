# Readiness, batch 4

Bone `bn-vzas6`, on `f8f41ef5`. **Not yet.** Again no function was skipped because of the language, and again too many ports need a costly workaround.

| Measure, by the reviewer's labels | Batch 1 | Batch 2 | Batch 3 | Batch 4 | Mark | |
|---|---|---|---|---|---|---|
| Functions skipped because of the language | 2 of 61 (3.3%) | 3 of 88 (3.4%) | 0 of 67 | 0 of 67 | at most 5% | met |
| Ports with a genuine, costly workaround | 9 of 24 (37.5%) | 9 of 24 (37.5%) | 8 of 24 (33.3%) | 9 of 24 (37.5%) | at most 20% | missed |

The marks and projects were fixed on the bone before any port was started. The authors' labels gave the same two numbers.

Four new agents walked Hexo, Karma, Hessian.js, Express, Shields, Mongoose, Pencilblue and Eslint (BugsJS, JavaScript) and Closure (Defects4J, Java). Bower, Node-redis and JacksonXml were not reached. A fifth agent, who ported nothing and was not told the marks or the earlier results, labelled every skip and workaround. It judged all 24 ports faithful. Its labels are in `review.json`, its summary in `review.md`.

## The nine ports

| Port | Missing | Kind | Caveat from the reviewer |
|---|---|---|---|
| Hexo-4 | a text path `join` that resolves `.` and `..` | library | |
| Hessian.js-1 | integers written as bytes, UTF-16 units | library | |
| Hessian.js-5 | integers written as bytes; `Bytes` from number literals | library, language | same function as Hessian.js-1 |
| Express-4 | a test for an IP address | library | |
| Mongoose-11 | recursion through a table, stopped by a list of visited names | language | |
| Shields-3 | the first text that is not empty; lenient numbers | library | partly a JavaScript rule |
| Shields-2 | lenient numbers | library | one small function, repeated in Shields-3 |
| Karma-15 | `distinctBy` | library | one function of one line |
| Pencilblue-5 | the type of an empty map | language | one line, only in tests |

Six ports remain without the last three. That reading was not fixed in advance and does not change the result.

## What the four batches say together

- The share of ports with a costly workaround has not moved: 37.5%, 37.5%, 33.3%, 37.5%. Every batch uses new projects, so this does not show that the changes in between were useless. It does show that they have not carried over to unseen projects enough to see.
- The cause has moved. In this batch 9 of the 12 costly entries are missing library functions. Mongoose-11 is the only port where the language forced a large change to the ported code itself.
- Each batch finds different missing functions. Fixing only what a batch names is therefore slow. Before batch 5 the library is compared with the Python and Rust standard libraries instead, for text, sequences, maps, bytes, integers and paths.
- The definition of a costly workaround includes any added function, even of one line. No Python or Rust baseline was measured, so we do not know what share those languages would get.

## A silent wrong answer

`p → regex.replace(pattern, "")` passes `check` and puts the text in the place of the replacement. A pipeline fills the last argument, while `std.text` and `std.regex` take the text first. Found in Karma-9.

## Limits

- Most projects are JavaScript, a language no earlier batch used.
- Few hard pure functions were reached: 20 of the 43 skips are for effects and 17 for size.
- The two Hessian.js ports share a function, and so do the two Shields ports.
- Closure-5 was skipped for size but is about as long as Hessian.js-1, which was accepted.
- The author of Shields, Mongoose and Pencilblue ran `fmt --check` over all port directories by accident and saw names of unformatted files. The reviewer sees no sign that it affected the ports.
- Upstream code was read, not run.
- The reviewer is an agent of the same model family as the authors.
- This report was written by the agent that built the language features under test. Nobody else has reviewed it.

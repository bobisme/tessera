# Readiness, batch 3

Bone `bn-vzas6`, on `bdd50262`. **Not yet.** No function was skipped because of the language, but too many ports still need a costly workaround.

| Measure, by the reviewer's labels | Batch 1 | Batch 2 | Batch 3 | Mark | |
|---|---|---|---|---|---|
| Functions skipped because of the language | 2 of 61 (3.3%) | 3 of 88 (3.4%) | 0 of 67 | at most 5% | met |
| Ports with a genuine, costly workaround | 9 of 24 (37.5%) | 9 of 24 (37.5%) | 8 of 24 (33.3%) | at most 20% | missed |

The marks and projects were fixed on the bone before any port was started. The authors' labels gave the same two numbers. The batches cover different projects, so the change from 9 to 8 does not measure the effect of the changes made in between.

Four new agents walked tornado, fastapi, spacy, Lang, Mockito, Cli, Csv, Codec and JacksonDatabind. Closure and JacksonXml were not reached. A fifth agent, who ported nothing and was not told the marks or the earlier results, labelled every skip and workaround. It judged all 24 ports faithful. Its labels are in `review.json`, its summary in `review.md`.

## The eight ports

| Port | Missing | Caveat from the reviewer |
|---|---|---|
| Codec-1 | text patterns | |
| Lang-6 | a loop that carries a position | |
| Cli-3 | `parseReal` for `.5` and `5.` | |
| Mockito-1, Mockito-3 | a case that holds its own type directly | one finding: successive fixes of one method |
| Csv-6 | a field of a parameter in `requires` | large only because of one function of one line |
| fastapi-3 | a map over an `Option` | only in a test helper |
| Codec-4 | default parameters | weakest: upstream has five constructors too |

With Mockito counted once and the last three left out, four findings remain. That reading was not fixed in advance and does not change the result.

## Gaps shared by two or more ports, small ones included

- Operations on `Option` and `Result`: Cli-1, Cli-2, Cli-3, Csv-2, fastapi-3.
- A type that holds itself without `Seq`: Mockito-1, Mockito-3, JacksonDatabind-17, fastapi-11. Gson-14 in batch 2 needed it too.
- One name for two things: Cli-1, Cli-2, fastapi-11, Codec-4.
- `mapValues` and `mapKeys`: tornado-13, fastapi-3, Csv-4.
- `flatMap` and `findMap`: Mockito-1, Mockito-3, Lang-4.
- A signature that returns a function: Lang-6, spacy-1.
- Character classes or patterns: Codec-1, Lang-5. Also ansible-6, keras-9, thefuck-1 and thefuck-6 before.

## Limits

- Zero language skips is weak evidence. 29 of the 43 skips are for effects, so few hard pure functions were reached, and no author attempted one and gave up.
- The brief differs from batches 1 and 2 in one phrase: recursion counts as a language skip only where Tessera refuses it.
- The author of Cli and Csv ran `check` and `test` over other agents' ports by accident and saw that Codec-1 passes, with its test names. The reviewer sees no sign that it affected those ports, but cannot rule it out.
- Upstream code was read, not run. Expected results come from reading it.
- The reviewer is an agent of the same model family as the authors.
- This report was written by the agent that built the language features under test. Nobody else has reviewed it.

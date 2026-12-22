# Readiness, batch 2

Bone `bn-vzas6`, on `b6731b68`. **Not yet.** The same mark was missed as in batch 1, by the same amount.

| Measure, by the reviewer's labels | Batch 1 | Batch 2 | Mark | |
|---|---|---|---|---|
| Functions skipped because of the language | 2 of 61 (3.3%) | 3 of 88 (3.4%) | at most 5% | met |
| Ports with a genuine, costly workaround | 9 of 24 (37.5%) | 9 of 24 (37.5%) | at most 20% | missed |

The marks and projects were fixed on the bone before any port was started. By the authors' labels, batch 2 had 2 skips and 11 ports with a costly workaround.

Four new agents walked black, PySnooper, ansible, pandas, keras, Gson, JxPath, Collections, Time and Chart. Tornado and JacksonDatabind were not reached. A fifth agent, who ported nothing, labelled every skip and workaround and judged all 24 ports faithful. Its labels are in `review.json`, its summary in `review.md`.

## What gets in the way

There are 11 genuine costly workarounds in 9 ports. Six are language limits and five are missing library functions. In batch 1 it was 2 and 16. The batches cover different projects, so this does not measure the effect of the changes made between them.

Gaps confirmed in two or more ports, small ones included:

- Variants and sequences cannot be map keys or set items: black-6, black-9, pandas-2, Time-5.
- No constants without parentheses: nine ports, all small.
- A variant type must fit on one line: black-6, Chart-7, Gson-14, pandas-9.
- A checked call ending in `?` needs `_ ←` on a line of its own: Collections-1, Gson-14, Time-1.
- No text patterns: ansible-6 and keras-9 here, thefuck-1 and thefuck-6 in batch 1.
- No `seq.find`: ansible-6, pandas-2.
- No NaN or infinities: JxPath-7, JxPath-14.

## Recursion

All three language skips are recursion over nested data: JxPath-4, JxPath-8 and JxPath-10. The reviewer wrote versions without it. They run, but take about twice the code and need an arbitrary step limit. Gson-1, Gson-16 and Gson-18 were skipped for size and need it too. Gson-14 could not declare a type that contains itself directly or through `Option`. In batch 1, luigi-6 was skipped for recursion.

## Limits

- Four of the 11 costly labels (Chart-2, Collections-1, Time-8 and `isSpace` in keras-9) are large only because a small function was added. Without them, 6 of 24 ports (25%) would remain, which still misses the mark.
- The reviewer could not run the originals, and worked out expected results by reading them.
- The reviewer is an agent of the same model family as the authors.
- One author ran `tessera primitives`, which the brief does not allow.
- This report was written by the agent that built the language features under test. Nobody else has reviewed it.

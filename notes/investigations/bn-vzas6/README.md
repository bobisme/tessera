# Is the language ready to compare with Python and Rust?

Bone `bn-vzas6`, batch 1, on `dcbf23ed`. **Not yet.** One of the two marks was met.

| Measure, by the reviewer's labels | Result | Mark | |
|---|---|---|---|
| Functions skipped because of the language | 2 of 61 (3.3%) | at most 5% | met |
| Ports with a genuine, costly workaround | 9 of 24 (37.5%) | at most 20% | missed |

The marks were fixed on the bone before any port was started. By the authors' own labels the results are 1 of 61 and 13 of 24, so both sets of labels lead to the same decision.

## What was done

Four agents walked bugs of BugsInPy (thefuck, httpie, luigi, sanic, matplotlib) and Defects4J (Math, Compress, Jsoup, JacksonCore) in order, and ported the fixed version of each function that fits in pure code of about 80 lines. They recorded every refusal and workaround. No agent reached black, Gson or Time. The brief is `brief.md`; ports, metadata and logs are in `ports/`.

A fifth agent, who ported nothing, classified every skip and workaround from the files and compared each port with the original on inputs of its own. It judged all 24 faithful, some of them reduced. Its labels and reasons are in `review.json`, written by `review.py`.

## What gets in the way

Genuine costly workarounds, 18 in 9 ports: 16 are missing library functions and 2 are language limits.

- Text: `endsWith`, `startsWith`, `removeSuffix`, split or replace at the first match, regular expressions, file extensions, URLs.
- Numbers: `ln`, `power`, and `exp`, `abs`, `sign` and `clamp` for one number.
- Sequences: `takeWhile` or `span`. Integers in another base.
- Language: `Stop` must return the type of the loop's state, and a program cannot ask whether arithmetic overflowed.

Small workarounds shared by ports of two or more agents: no `any`, `all`, `contains`, `last`, `drop`, `max` or integer range; `split`, `join` and `replace` return a `Result` or need a size limit; f-strings accept no calls; lambdas cannot take a tuple apart; no named constants.

Messages: 13 of 23 refusals led the author to the fix. Two agents were misled by an import that conflicts with a built-in name, where the message says to rename and the fix is to delete the import. A function named `match` breaks every `match` expression in its file.

Recursion: only luigi-6 was skipped for it. With an explicit stack it takes 36 code lines instead of 10. The reviewer found recursion behind three more skips (Jsoup-2, luigi-3, luigi-7) and beside two ports (Jsoup-3, luigi-9), where other reasons applied first.

## Limits

- The sample is small, and JacksonCore-4 to 6 are very short.
- Six accepted functions per agent leave out the later projects.
- The reviewer is an agent of the same model family as the authors, and judged which workarounds were avoidable.
- A reboot wiped `/tmp` after the ports and during the review. The files were rebuilt by repeating the agents' recorded writes. The rebuilt ports pass `test` and `check`, and give the same counts as before the reboot. The reviewer had finished its labels, but not its prose summary or final message, so its doubts are known only from the reasons in `review.json`.
- This report was written by the agent that built the language features under test, from the reviewer's labels. Nobody else has reviewed the report.

## Next

Fix the gaps that two or more ports share, then run another batch on unseen projects against the same marks. These ports are now seen, so they can only serve as a regression check.

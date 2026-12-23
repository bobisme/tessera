# Readiness, batch 5, with a Python baseline

Bone `bn-vzas6`, on `a2fc8dfc`. **The costly-workaround mark is missed for the fifth time, and Python misses it on the same functions too.**

| Measure, by the reviewer's labels | Batch 1 | Batch 2 | Batch 3 | Batch 4 | Batch 5 | Mark | |
|---|---|---|---|---|---|---|---|
| Functions skipped because of the language | 3.3% | 3.4% | 0% | 0% | 1 of 53 (1.9%) | at most 5% | met |
| Ports with a genuine, costly workaround | 37.5% | 37.5% | 33.3% | 37.5% | 7 of 24 (29.2%) | at most 20% | missed |

The marks, the projects and the baseline's role (reported, never changing the mark) were fixed on the bone before any port. The source is GitBug-Java `fe986fb7`, 54 projects without jsoup, dealt to four agents. Four other agents ported the same 24 functions to Python 3.14 with its standard library, without seeing the Tessera ports. One reviewer labelled both sets by the same rules and was not told the marks or earlier results.

## Tessera and Python

| Ports with a genuine, costly workaround, of 24 | Tessera | Python |
|---|---|---|
| All (the measure of the mark) | 7 (29.2%) | 8 (33.3%) |
| Without those that only copy a rule of Java | 5 (20.8%) | 4 (16.7%) |
| Without those that come only from porting more of the original | 7 (29.2%) | 6 (25.0%) |
| Without either | 5 (20.8%) | 2 (8.3%) |

The two filters were added to the review after the authors' labels were known and before the review started. In 9 of 24 pairs the Python port covers more of the original; the Tessera port never does.

- As measured, the mark asks for more than Python delivers here.
- With both filters Tessera needs more costly workarounds. 24 pairs are too few to say how large the difference is, or that there is one.
- By single entries the gap is wider: 16 genuine large ones in Tessera, 9 in Python; 11 and 5 without Java's rules.

## The gaps, without Java's rules

`std.bytes` Base64; a sort that takes a comparison, and a three-way comparison; reading a field of a `Json`; building an address with validation; calendar dates; `toRadians`, `toDegrees`, `remainder` on `Real`; a polynomial (possibly style); tolerances in table rows; recursion on a shorter slice of `Bytes`. All but the last two are library functions.

## Limits

- The functions are easier than in earlier batches. One returns a constant (nbvcxz). So 29.2% against 37.5% does not show an improvement.
- Three ports have a difference that their author did not list, each on unusual input: common-custom-user-data and dotenv-java in Tessera, jwarc in Python. I ran the three inputs and the ports answer as the reviewer says; what Java answers rests on the reviewer's knowledge.
- Any added function counts as large, even of one line. The reviewer thinks that this raises Tessera's count more than Python's.
- Python's authors a and b recorded no refused attempts, so attempts cannot be compared.
- The baseline measures workarounds only: not time, cost, wrong answers or later edits.
- Protocol slips: author b printed one of d's ports after finishing its own. Author d ran `fmt`, `check` and `test` over all port directories, which could change the layout of other agents' files. All ports passed when rerun.
- Upstream code was read, not run. Authors and reviewer are agents of one model family.
- This report was written by the agent that built the language features under test. Nobody else has reviewed it.

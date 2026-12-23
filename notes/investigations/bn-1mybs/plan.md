# Plan: agents writing Tessera, Python and Rust

**Proposed. Nothing has started.** Bob approves the plan and its marks first. They then stay fixed.

## Question

Does an agent that writes and later changes a program get more correct results in Tessera than in Python or Rust, and what does that cost?

The outcome that matters most is the **silent wrong answer**: the program ends normally and its answer is wrong. A program that fails with an error is also not correct, but somebody notices.

## Design

| | |
|---|---|
| Tasks | 8, each with a first version and two later changes |
| Languages | Tessera, Python, Rust |
| Agents | 3 fresh ones for each task and language: 72 write, and 72 others make the two changes |
| Model | the same one for all, with the same tools and the same limit on tokens |

- **Fresh agents make the changes.** Each gets one program that another agent wrote, its visible tests and the two changes, one after the other. That is what maintenance looks like.
- **The interface is the same.** A program reads JSON from standard input and writes JSON to standard output, so one set of hidden tests judges all three languages.
- **Libraries.** Tessera: `std`. Python 3.14: its standard library. Rust: its standard library, `serde`, `serde_json`, `regex` and `chrono`. Without these Rust would be judged on writing a JSON parser.
- **Agents are told** the task, the language, three example inputs with answers, and to stop when they believe the program is right. They are not told that languages are compared, or that hidden tests look for silent errors.
- **Tessera agents** get the frozen `GUIDE.md`, `TYPES.md`, the library sources and the binary. They have not seen the language in training, and that counts as a cost of the language.

## Tasks

Another agent writes them. It is told that they must suit any language, and not that Tessera takes part. Each is a small tool of the kind people really ask for, about 60 to 200 lines in Python: reports from records, schedules and dates, prices and rounding, merging and checking data, text formats, simple statistics. Every task states what to do with bad input. No task needs files, a network or threads.

I may refuse a task only because it needs something outside this list. Every refusal is written down with its reason.

**The answers are checked first.** Two more agents each write a solution in TypeScript, a language that is not compared, from the task text alone. Where the two disagree, the task text is unclear or a test is wrong, and the author repairs it. Hidden tests are at least 40 for each version of a task, among them bad input, empty input, ties, limits and large numbers.

## Pilot

Two extra tasks, one agent for each language, writing and changing: 12 runs. They are not part of the result. The pilot answers three things:

1. Do the measurements work, above all tokens for each run?
2. What will the full run cost? Bob sees that number before it starts.
3. Are the tasks hard enough? Six more Python agents write the first versions. If fewer than 2 of the 7 Python programs fail some hidden test, the task author makes the tasks harder. In an earlier trial here all eight agents passed at once, and nothing could be learned from it.

Only Python results are used to set the difficulty, so it is not tuned to Tessera.

## Measures and marks

A "result" is one program at one of its three versions: 8 tasks × 3 agents × 3 versions = 72 for each language.

| | Measure | Tessera passes if |
|---|---|---|
| 1 | Results with at least one silent wrong answer | at most half of Python's share, and not above Rust's |
| 2 | Results that pass every hidden test | not more than 5 points below the better of Python and Rust |
| 3 | Tokens for each run, median over tasks of the ratio to Python | at most 2 |
| 4 | Time on a large input, native build, median over tasks | below Python's, and at most 2 times Rust's |

Measure 1 decides whether Tessera helps. Measures 2 to 4 say whether the price is acceptable.

Also reported, deciding nothing: tests that a change broke; how the program failed where it did fail; tokens without reading documentation; calls to the compiler or tests; program length; build time; time in the interpreter; tasks where a native build is refused.

**How sure it is.** Runs of one task resemble each other, so uncertainty is computed by drawing whole tasks again (10,000 times), with a 90% interval. If the interval for measure 1 includes "no difference from Python", the report says "not shown", whatever the mark says. With 8 tasks only a large difference can be shown.

**If Python has fewer than 8 results with a silent wrong answer**, measure 1 is not decided: there was too little to improve.

## What follows from each outcome

| Outcome | Next |
|---|---|
| 1 to 4 pass | Repeat on new tasks with another model before claiming it anywhere |
| 1 passes, 3 or 4 misses | Tessera helps but costs too much: work on documentation, messages or native builds, whichever the costs show |
| 1 misses, 2 passes | No benefit shown for ordinary programs. Look at which mistakes were made, and whether contracts or checks would have caught them |
| 1 and 2 miss | Stop adding features. Decide with Bob what Tessera is for |

## Rules

- One run. No repairs to Tessera, its documentation or the tasks after the pilot, and no run is repeated because of its result. A run that a tool or machine fault stopped is repeated, and listed.
- The hidden tests are judged by a script. Another agent, who is not told the marks, checks a sample of 30 judgements, every silent wrong answer in Tessera and as many in Python, and whether a disputed test really follows from the task text.
- All programs, prompts, test results and token counts are kept.

## Known weaknesses

- One model, and tasks written by the same model family. Its habits in Python and Rust are far better trained than those in Tessera.
- I built parts of Tessera, wrote this plan and will run it. The task author, the solvers and the reviewer are separate agents, but of the same family.
- Small tools do not show how a language does in a large code base.
- Tessera did not pass the readiness test before this (`bn-vzas6`): its mark was missed five times, so missing library functions can still add cost.

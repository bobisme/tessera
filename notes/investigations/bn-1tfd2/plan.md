# Plan: which mistakes do agents make, and what would catch them?

In place of the comparison with Python and Rust, which is on hold. That would have given a score. This gives a list of mistakes, and decides which language features come next.

## Questions

1. What do agents get wrong when they write and change realistic programs?
2. Did types, contracts, the agent's own tests or a failure at run time catch it?
3. What would have caught it, shown on the actual wrong program?
4. Which mistakes does Tessera's own design cause?

## Design

| | |
|---|---|
| Tasks | 8 tools, each with a first version and two later changes |
| Languages | Tessera and Python |
| Agents | 2 fresh ones for each task and language write version 1: 32. For each program one other fresh agent makes both changes: 32 |
| Interface | a function from the input text to the output text, so one set of hidden tests judges both languages |

- Python shows which mistakes are made in any language. It is not an opponent here, and 16 programs each are too few for a comparison.
- Writers get the task, three examples and the instruction to work as they would for a user, and to say when they are done. They are not told about hidden tests or what is studied. Nobody suggests contracts or tests to them; whether they use them is part of the result.
- The Tessera binary, `GUIDE.md`, `TYPES.md` and the library are frozen before the first writer starts.
- The agent that makes the changes gets the program and the task text of the version before, but not the writer's notes.

## Tasks

Another agent writes them. It knows that a program turns text into text, but not which languages or what is studied. Two more agents solve every version in TypeScript from the text alone. Where they disagree, the text is unclear or a test is wrong, and the author repairs it before any writer starts. At least 40 hidden tests for each version.

**Difficulty.** Four Python agents write version 1 of four of the tasks first. If all four programs pass every hidden test, the author makes the tasks harder. These four programs are not used otherwise.

## What is recorded for each mistake

A mistake is one cause of failing hidden tests in one program. Several tests with one cause are one mistake. For each:

| Field | Values |
|---|---|
| `result` | silent wrong answer, or a failure that somebody would notice |
| `phase` | first version, new behavior of a change, old behavior broken by a change, or old mistake kept |
| `cause` | task text misread; case not thought of; wrong algorithm or formula; rounding or number type; order or ties; text and Unicode; wrong use of the language or library; edit missed a place |
| `invited` | whether the language's design led to it, and how |
| `seen` | what the agent had that could have shown it: nothing, a warning, an own test, a contract |
| `catcher` | the cheapest thing that would have caught it, **tried on the wrong program**: a type, a contract, an example derived by the tool, a view of intermediate values, a difference report after an edit, nothing in a language |

Mistakes made and repaired on the way, from the agents' logs, are listed separately with the message that led to the repair, or did not.

A separate agent labels them. A second one labels one third again without seeing the first labels, and the report gives how often they agree. I propose no label.

A contract counts as a catcher only if someone could write it from the task text without knowing the mistake. The labeller writes it, and also runs it on a correct program, where it must hold.

## How it decides

Fixed before any result:

- A mistake class leads to a proposal for the language if it occurs in Tessera in at least 3 programs from at least 2 tasks, and a catcher was shown to work on at least 2 of them.
- Classes are ranked by the number of programs with a silent wrong answer.
- If at least half of all silent wrong answers have the catcher "nothing in a language", the recommendation is to stop adding types and proofs for this purpose, and to work on showing assumptions and intermediate values.
- With fewer than 10 mistakes in Tessera, there is no ranking, only a list.

Bob decides on every proposal. A feature that follows from this is tested on new tasks, because these ones are then known.

## Known weaknesses

- Causes and catchers need judgement, and all agents are of one model family.
- I built parts of Tessera and wrote this plan.
- Tools of one file do not show mistakes between modules.
- Agents know Python from training and Tessera only from its documentation. Mistakes from that are labelled as wrong use of the language, and may shrink with better documentation.
- The programs are pure functions on text. Effects, arrays and concurrency are not covered.
- Agents start in this repository, so its instructions may tell them that Tessera exists. The task author and the TypeScript solvers are not told that it is involved, but could guess.

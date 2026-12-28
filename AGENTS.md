# Tessera

> **Work continues in `~/src/tessera-ocaml`** (Bob, 2026-12-28), a new compiler for the same language. The rewrite here is off: do not
> start or go on with tasks of this project unless Bob asks for it. It stays as a source of test programs and expected results.

Tessera is an experimental **array programming language for AI agents**. Write a calculation as a pipeline, inspect every intermediate value, or describe the result you want and ask Tessera to find a program that produces it.

## Primary directives

1. **Iterate quickly.** If any step in the development cycle is too slow, whether it be build time, test time, review time, etc, then fix it or call it out.

## Goals

- **Keep array programs short and readable.** Name a shared value when it helps. Use compact array notation when the pattern is clearer in symbols.
- **Make clear programs fast by default.** Aim to match or beat hand-optimized Rust on the same hardware. Use mathematical structure and inferred types to choose better algorithms, avoid unnecessary allocations and preserve checked arithmetic and failure behavior.
- **Measure performance reproducibly.** Compare against strong baselines on frozen and unseen workloads. Report regressions alongside wins and keep single-core results separate from parallel speedups.
- **Make every step inspectable.** People and agents should be able to follow the same typed graph from source to result, see where a calculation can fail, and understand why an optimization applies.
- **Make verification cheap enough to use on every edit.** State guarantees alongside the program. Let Tessera find counterexamples, generate proofs and check that a faster implementation preserves behavior.

## Workflow Rules

- Use bones (`bn --help`) to track all tasks, goals, and bugs.
- Before adding a language feature, intrinsic or optimization, read [the rules](notes/language/adding-features.md). In short:
  - Build ahead what we can anticipate, if comparable languages have settled the design or it is small and easy to undo. New or large designs wait for two real uses, one of them in a real program such as `tstat`. Build the general form, with no application-specific Rust.
  - Every workaround gets a bone, and a comment in the code naming it.
  - New special-case optimizations are paused unless a profile of a real program justifies one. Work already in progress may finish.
- For synthesis research, see `bn show bn-2gs6` and `bn list -l research-frontier --state open,doing -n 0`. At a pivot, record the evidence and resume condition on the outgoing bone and mark the recommended experiment `research-next`.
- Run tests with `cargo nextest run`. Split any test that it reports as slow (`bn-34nx`).
- Do all work in maw (`maw --help`) workspaces.
- Use American spelling in prose, code and names: color, behavior, meter, canceled.
- Merge from the main checkout with `flock -w 60 .bones/lock maw ws merge NAME --into default --destroy`. The lock makes `bn` wait, because a `bn` update written during a merge can be lost (`bn-18qfy`). When integrating submissions through another workspace, verify their work landed, then destroy the merged source workspaces too. Preserve active work and any unmerged changes.
- Use the `investigation` skill for root-cause analysis, performance measurements, competing explanations, and other work requiring several pieces of evidence. If unavailable, run `investigation docs agents`.
- Check `./notes/investigations/` and its older subdirectories for related cases first. Prefer a new case in `investigation --workspace ./notes/investigations/` for a new question. Record the workspace path and case ID on the bone. Coordinate concurrent edits to the same case.
- Seek independent review for consequential claims and recommendations. Disclose self-review. For a report, check and submit the same Markdown file with `report check` and `report submit` before sharing. Use `./notes/investigations/<bone-id>.md` for new reports; keep existing paths when revising. Record the report ID and revision on the bone.

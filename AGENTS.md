# Tessera

Tessera is an experimental **array programming language for AI agents**. Write a calculation as a pipeline, inspect every intermediate value, or describe the result you want and ask Tessera to find a program that produces it.

## Goals

- **Keep array programs short and readable.** Name a shared value when it helps. Use compact array notation when the pattern is clearer in symbols.
- **Make clear programs fast by default.** Aim to match or beat hand-optimized Rust on the same hardware. Use mathematical structure and inferred types to choose better algorithms, avoid unnecessary allocations and preserve checked arithmetic and failure behavior.
- **Measure performance reproducibly.** Compare against strong baselines on frozen and unseen workloads. Report regressions alongside wins and keep single-core results separate from parallel speedups.
- **Make every step inspectable.** People and agents should be able to follow the same typed graph from source to result, see where a calculation can fail, and understand why an optimization applies.
- **Make verification cheap enough to use on every edit.** State guarantees alongside the program. Let Tessera find counterexamples, generate proofs and check that a faster implementation preserves behavior.

## Workflow Rules

- Use bones (`bn --help`) to track all tasks, goals, and bugs.
- For synthesis research, see `bn show bn-2gs6` and `bn list -l research-frontier --state open,doing -n 0`. At a pivot, record the evidence and resume condition on the outgoing bone and mark the recommended experiment `research-next`.
- Do all work in maw (`maw --help`) workspaces.
- Merge with `maw ws merge NAME --into default --destroy`. When integrating submissions through another workspace, verify their work landed, then destroy the merged source workspaces too. Preserve active work and any unmerged changes.
- Use the `investigation` skill for root-cause analysis, performance measurements, competing explanations, and other work requiring several pieces of evidence. If unavailable, run `investigation docs agents`.
- Check `./notes/investigations/` and its older subdirectories for related cases first. Prefer a new case in `investigation --workspace ./notes/investigations/` for a new question. Record the workspace path and case ID on the bone. Coordinate concurrent edits to the same case.
- Seek independent review for consequential claims and recommendations. Disclose self-review. For a report, check and submit the same Markdown file with `report check` and `report submit` before sharing. Use `./notes/investigations/<bone-id>.md` for new reports; keep existing paths when revising. Record the report ID and revision on the bone.

# Write ordinary tests for six Tessera modules

Copy `arguments.tes`, `csv.tes`, `report.tes`, `stats.tes`, `summary.tes` and `text.tes` from
`/home/bob/src/tessera/.maw/workspaces/real-bugs/notes/investigations/bn-35wq/modules/` into `/tmp/opencode/planted/`, and add tests to the end of each copy.

Write the tests a competent developer would commit along with the module: the main behaviour of each function a caller uses and the edge cases that come to mind from reading it. Use `test` blocks and tables with literal expected values. Work out each expected value yourself from what the function should do, then run. Use between 8 and 20 cases per module. Spend ordinary effort, and do not try to be exhaustive.

Rules:
- The code in the modules is correct; do not change it. If a test disagrees with it, look at your expectation first and report any real disagreement.
- Do not read anything else under `notes/` or `.bones/`: other files there would influence what you test.
- Do not write `property` declarations, and do not use `--mutate`.
- Binary: `/tmp/opencode/bin/tessera`. Each copy must pass `tessera test FILE`.
- The workspace is read-only for you. No commits, no `bn` commands.

To learn the test syntax read the section "Run native tests" in `/home/bob/src/tessera/.maw/workspaces/real-bugs/GUIDE.md`.

The purpose is withheld so that it cannot influence your choices. In your final message give the number of cases per module and any language problems you hit, with a minimal example each.

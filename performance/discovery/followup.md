# Follow-up protocol

After the [first draw](first/results.tsv), optimize the interpreter, freeze the changes, replay seed `5325092514242400733` as a regression set, then draw one new seed. Keep both runs, including misses and regressions. Seed 42 remains the development input. No further optimizer edits between scored runs.

Use the [original scoring rules](protocol.md). The only harness changes since `1330472` are routing the timed window call through the interpreter's new `window_kernel`, reporting its selected plan and requesting an export for every newly supported choice. `rolling` uses a single writable vector. Slashes delimit independently optimized regions and intervening maps. The generator, Rust comparators, input sizes, timing loop and Lean timeout remain unchanged. Compare replay case IDs, source text and input lengths with the published first draw before reporting changes.

Count a Lean pass only when the entire export checks. Exports for mixed pipelines include a rolling identity through the pointwise maps and sparse identities for each linear region. These are separate integer theorems. They do not check the cost decision, memory reuse or the Rust bounds implementation.

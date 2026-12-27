# Offline CPU training on Tiny Shakespeare

Provide a local copy of [the pinned Tiny Shakespeare edition](https://github.com/karpathy/char-rnn/tree/master/data/tinyshakespeare).
The CPU example reads only the supplied file through `std.fs`, caps the
read at the pinned edition's byte length, and verifies the SHA-256 digest
before preparing the text. It uses Tessera's seeded row batches, batched
Transformer and grouped CPU AdamW. No network access is required.

```sh
cargo run --offline --release --example shakespeare_train -- \
    --corpus /path/to/tinyshakespeare.txt --steps 1 --save target/shakespeare-cpu.json
cargo run --offline --release --example shakespeare_train -- \
    --corpus /path/to/tinyshakespeare.txt --steps 1 --resume target/shakespeare-cpu.json \
    --save target/shakespeare-cpu.json --prompt "JULIET: "
cargo test --offline --example shakespeare_train
cargo test --offline --example shakespeare_train flat_adapter_parity_with_imported_python -- --ignored
```

The model has 39 trainable tensors and 1,098,240 parameters at vocabulary
65. Each invocation validates every complete 256-prediction block and
reports nats per prediction and perplexity. `--generate N` controls the
number of new runes, and `--generate 0` skips sampling. Generation uses
the last 64 runes as context and a separate key from training.
`--steps` counts additional updates when resuming. Use the same build
and `--seed` (default 9001) to resume. The CPU checkpoint includes the
edition, alphabet, model shape, numerical/sampling policy, optimizer
settings, next step, weights and both moment tensors.

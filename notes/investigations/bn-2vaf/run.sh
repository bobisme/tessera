#!/usr/bin/env bash
# Score one draw: run.sh SEED OUT_DIR. See protocol.md.
# Writes OUT_DIR/cases.tsv, OUT_DIR/results.tsv and OUT_DIR/proofs/.
# Lean 4.36.0 comes from mise.toml at the repository root.
set -euo pipefail
seed=$1
out=$2
here=$(dirname "$0")
root=$here/../../..
mkdir -p "$out"
python3 "$here/draw.py" "$seed" > "$out/cases.tsv"
# The six earlier unrelated controls are the last six composition cases.
tail -n 6 "$root/performance/composition/first.txt" | sed 's/^/controls\t/' >> "$out/cases.tsv"
cargo build --release --quiet --example shortest_trial --manifest-path "$root/Cargo.toml"
(cd "$root" && ./target/release/examples/shortest_trial "$out/cases.tsv" "$out/proofs") > "$out/results.tsv"

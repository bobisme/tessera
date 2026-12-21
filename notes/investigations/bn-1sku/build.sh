#!/usr/bin/env bash
# Build the same worker against both original revisions in fresh snapshots.
set -euo pipefail
root=$PWD
mkdir -p "$root/target"
out=$(mktemp -d "$root/target/count-probe.XXXXXX")
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"$out/build"}
versions=(35db1b44 52f634b8)
if [[ ${1:-} == --candidate ]]; then versions=(52f634b8 candidate); fi
for rev in "${versions[@]}"; do
    mkdir "$out/$rev"
    git archive "${rev/candidate/52f634b8}" | tar -x -C "$out/$rev"
    if [[ ${1:-} == --candidate ]]; then
        cp examples/record_count_probe.rs "$out/$rev/examples/"
        if [[ $rev == candidate ]]; then
            cp src/composite/scalars/data_plan/markers.rs "$out/$rev/src/composite/scalars/data_plan/"
        fi
    else
        git show f311c104:examples/record_count_probe.rs > "$out/$rev/examples/record_count_probe.rs"
    fi
    # A shared Cargo cache can otherwise reuse a newer snapshot's rlib.
    touch "$out/$rev/src/lib.rs"
    cargo build --locked --release --manifest-path "$out/$rev/Cargo.toml" --example record_count_probe
    cp "$CARGO_TARGET_DIR/release/examples/record_count_probe" "$out/$rev/worker"
done
printf '%s\n' "$out"

#!/bin/sh
# Run from the repository root. The two builds share target/frozen/trial.
set -eu
core=${1:-8}
mkdir -p target/specialize
taskset -c "$core" cargo run -q --example frozen > target/specialize/default-1.tsv
taskset -c "$core" target/frozen/trial > target/specialize/default-2.tsv
taskset -c "$core" target/frozen/trial > target/specialize/default-3.tsv
taskset -c "$core" cargo run -q --example frozen -- --train > target/specialize/trained-1.tsv 2> target/specialize/choices.log
taskset -c "$core" target/frozen/trial > target/specialize/trained-2.tsv
taskset -c "$core" target/frozen/trial > target/specialize/trained-3.tsv

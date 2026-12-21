install:
  cargo install --locked --path .

clean-cpu-release:
  #!/usr/bin/env bash
  set -euo pipefail
  if [[ "$(uname -ms)" != 'Linux x86_64' ]] || ! getconf GNU_LIBC_VERSION >/dev/null; then
    printf '%s\n' 'clean-cpu-release requires x86-64 Linux with glibc' >&2
    exit 1
  fi
  for tool in bwrap readelf rustc cargo timeout; do
    command -v "$tool" >/dev/null || { printf 'clean-cpu-release requires %s\n' "$tool" >&2; exit 1; }
  done
  corpus="${TESSERA_SHAKESPEARE_CORPUS:-}"
  if [[ ! -f "$corpus" || ! -r "$corpus" ]]; then
    printf '%s\n' 'Set TESSERA_SHAKESPEARE_CORPUS to a readable copy of the pinned Tiny Shakespeare file.' >&2
    exit 1
  fi
  # Fail before compiling if this host cannot create deployment namespaces.
  bwrap --die-with-parent --unshare-all --ro-bind / / -- true
  mkdir -p target/tmp
  export TMPDIR="$PWD/target/tmp" CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
  cargo test --offline --locked -j2 --features durable-sqlite --lib \
    sqlite_full_requires_reopen_and_preserves_committed_state
  timeout --kill-after=10s 20m cargo test --offline --locked -j2 \
    --test native_deployment --test native_ordered --test native_tasks --test native_training \
    --test native_simulation_profiles --test shakespeare --test native_recovery \
    --features durable-sqlite --test native_recovery_kill --bin tessera \
    clean_cpu_namespace -- --ignored --test-threads=1

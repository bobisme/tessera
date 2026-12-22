install:
  cargo install --locked --path .

# Preview the website locally, reloading as you edit
www-serve:
  mise run www-setup
  cd www && mise exec -- bun run dev

# Check the website and deploy it to tessera.bob.cx
www-deploy:
  mise run www-deploy

distributed-release:
  #!/usr/bin/env bash
  set -euo pipefail
  [[ $(uname -s) == Linux ]] || { echo 'requires Linux' >&2; exit 1; }
  export TESSERA_PG_BIN="${TESSERA_PG_BIN:-/usr/bin}"
  export TESSERA_TEST_POSTGRES_BIN="$TESSERA_PG_BIN"
  export TESSERA_PSQL="${TESSERA_PSQL:-/usr/bin/psql}"
  for tool in postgres initdb pg_ctl pg_basebackup; do
    [[ -x "$TESSERA_PG_BIN/$tool" ]] || { echo "missing $TESSERA_PG_BIN/$tool" >&2; exit 1; }
  done
  [[ -x "$TESSERA_PSQL" ]] || { echo "missing $TESSERA_PSQL" >&2; exit 1; }
  unset PGHOSTADDR PGSERVICE PGOPTIONS PGDATABASE PGHOST PGPORT PGUSER
  mkdir -p target/tmp
  export TMPDIR="$PWD/target/tmp" CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
  test_pg() {
    cargo test --locked --offline --features durable-sqlite,durable-postgres -j2 "$@" \
      -- --include-ignored --test-threads=1
  }
  test_pg --lib postgres_workflow_parity
  test_pg --bin tessera generated_worker_uses_both_journals
  test_pg --test postgres_journal --test downstream_fencing --test pg_replica \
    --test postgres_replication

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

# Native workflow adapter v1

This is a reusable **host-side Rust library**, not a generated application
host, C ABI, packaged launcher, or CLI integration. Its versioned synchronous
entry accepts only a verified, pure `(Int, Int) → Int` native SSA function.
The trusted integrator must bind an exact function signature and pin the
program and `native-i64/1` codec identities when opening the production
journal. Arguments are previous head (zero for a new workflow) and event;
the returned integer becomes the next head. The adapter records an eight-byte
little-endian event and a version-tagged i64 head.

The adapter delegates atomic commits, deduplication queries, and recovery to
`WorkflowJournal`, including the optional SQLite and PostgreSQL implementations.
It does not dispatch committed intents or acknowledge input. It propagates
journal errors: a potentially ambiguous storage error requires reopening and
reconciliation, not a blind retry. Every recovered head is codec-checked before
returning the snapshot. Values and control dependencies must be explicitly
classified public before any journal or kernel call.

As in the underlying journal, a previously consumed event ID with identical
event bytes is a retry: the original revision is returned without running the
kernel again or publishing new commands. The trusted caller must reuse the
same logical transition and command intent on retry; changing commands does
not revise an existing event. Concurrent writers still rely on the journal's
revision check at commit.

Simulation timers delegate synchronously to the production virtual `World`
and work without either storage feature. This is **not** emitted-kernel
simulation: native effects, simulated kernel fuel, scheduling, replay,
resumable frames, fencing and launcher/provider integration are not supplied
here. Unsupported components and protocol versions are rejected before use.
The unsafe kernel binding requires stable, admitted, non-unwinding code with
the exact documented calling convention; it must not perform effects or retain
borrowed pointers. Do not expose it to untrusted callers.

Features `durable-sqlite` and `durable-postgres` independently enable the
corresponding existing Tessera services. With neither feature, journal
negotiation refuses and the virtual timer interface remains available.

From the repository root, on x86-64 GNU/Linux with `cc`, `nm` and the
[LLVM helper](../../notes/language/native-backend-guide.md#build-the-llvm-helper):

```sh
cargo check --locked --manifest-path runtime/native_workflow/Cargo.toml --all-features
cargo test --locked --no-default-features --features native-cranelift,durable-sqlite \
  --test native_workflow_adapter
```

The test captures the real Cranelift and LLVM object during the normal native
CLI link, loads it through a test-only C shim, and tests commits, retries,
checked failure, intent recovery and restart against SQLite. It masks Rust and
Cargo during native application builds. The PostgreSQL counterpart is ignored
by default and requires the private server fixture and
`TESSERA_TEST_POSTGRES_BIN`; it is not a substitute for the distributed release
gate. Neither test establishes support for effectful workflows.

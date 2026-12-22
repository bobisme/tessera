# Native emitter workflow admission

Cranelift and LLVM currently support **production CPU** builds only. Explicit
`--backend cranelift` or `--backend llvm` with `--profile simulation`, `replay`
or `durable` fails closed; it does not fall back to the Rust application
compiler. For supported production entries, [ordered stdout and stderr](native-backend-guide.md#opt-in-to-ordered-stdout-and-stderr)
require `--native-effects` at build time and explicit grants at execution.
Those grants do not enable simulation, journals or recovery. Track provider
coverage in `bn-ify7`, task ownership in `bn-3io6`, and workflow and optional
storage qualification in `bn-3kk7`.

On Linux x86-64 glibc with `cc`, `nm`, binutils and the
[LLVM helper](native-backend-guide.md#build-the-llvm-helper):

```sh
CARGO_PROFILE_DEV_DEBUG=0 CUDA_VISIBLE_DEVICES= \
  cargo test --locked --no-default-features --features native-cranelift \
  -j4 --test native_workflow_admission
```

The gate builds an actual trusted local runtime package and a pure executable
for each emitter, runs those executables, and checks production inventory.
It masks Rust and Cargo with invocation-recording failing shims during every
application build. It then checks simulation, replay and durable admission
using pure and existing schedule, failure and timer fixtures. The real effectful
fixtures are also refused in production, with a specific unsupported host
effects diagnostic. Missing runtime, a missing required launcher component and
incompatible ABI requirements refuse publication, and a pre-existing output
survives a refused durable build.

The `native-cranelift` feature is required for the gate itself; without it this
platform-gated test is not selected. Repeat with `native-cranelift,durable-sqlite`,
`native-cranelift,durable-postgres`, and all three features to exercise independent
compiler feature configurations. An empty storage inventory and absence of
direct SQLite/libpq ELF dependencies in a pure native app do not prove all
transitive or static dependency properties.

Existing `native_simulation_profiles`, `native_recovery`,
`native_durable_driver` and `workflow_audit` tests exercise the **Rust CPU
reference**, not these new emitters. Their ignored clean-host cases need
bubblewrap and unprivileged namespaces. `just distributed-release` additionally
needs its private PostgreSQL fixtures and server tools. Running these reference
gates does not establish that either explicit native emitter supports those
workflows or adapters.

The [host workflow adapter](../../runtime/native_workflow/README.md) accepts
verified pure `(Int, Int) → Int` kernels. The host binds the program and
codec identities and opens a journal. Run `native_workflow_adapter` to
check commit, duplicate events, recovery and checked failures on emitted
objects. This boundary is separate from CLI profile admission. It cannot
resume an effectful program or dispatch its commands.

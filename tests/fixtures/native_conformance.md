# Native executable conformance fixture

`native_conformance.json` contains authored sources, command-line shapes and
input bytes. The integration test adds twelve inputs per program from the
fixed LCG seed 734. Each admitted case runs in the interpreter, production Rust,
Cranelift and LLVM. Native status, output and full structured failures must
match the interpreter. Five stock Rust diagnostic disagreements are recorded
as exact expected JSON, not normalized; a change or resolution fails the test.
The unsupported scalar `toByte` operation and ordered host effects are
distinct explicit build-refusal rows. String input support is being integrated
and is not used as a negative control here.

Run on x86-64 GNU/Linux with Rust, C toolchain, clang 23 and the Cranelift
feature installed. Both emitters are required; a missing clang is a failure:

```sh
CARGO_PROFILE_DEV_DEBUG=0 TESSERA_CONFORMANCE_TOOL_RECORD="$PWD/native-conformance-tools.json" \
  cargo test --no-default-features --features native-cranelift -j4 \
  --test native_conformance -- --nocapture
```

CI can retain `native-conformance-tools.json` and the test log as artifacts.
The record includes compiler versions, target and the Cranelift lockfile
version. No workflow configuration is implied. This is a bounded conformance
slice, not effect-trace coverage or certification of every supported program.

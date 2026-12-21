# Native CPU clean-host deployment gate

`tests/native_distribution_deploy.rs` exercises the actual scalar
`tessera build --backend cranelift` and `--backend llvm` paths against a
prebuilt v1 runtime package and `native-launcher-v1`. This gate checks
clean-host deployment. The separate
[four-way conformance gate](../../tests/fixtures/native_conformance.md)
(`bn-1pf5`) compares admitted program behavior against the interpreter and
Rust. The deployment fixtures cover scalar/helper, UTF-8, filtered vector outputs and
reduction, and ranked transpose/matrix multiplication, not effects or
arbitrary programs.

On Linux x86-64 GNU with GCC, clang-23, `nm` (distribution assembly only), `readelf`, `strace`,
bubblewrap and unprivileged user/network namespaces:

```sh
CARGO_PROFILE_DEV_DEBUG=0 CUDA_VISIBLE_DEVICES= \
  taskset -c 0-5,7-63 cargo test --locked --no-default-features \
  --features native-cranelift -j4 --test native_distribution_deploy \
  -- --ignored --nocapture
```

The test deliberately fails rather than silently skipping either backend.
Building the Tessera compiler and the runtime distribution occurs **before**
isolation and does use Rust/Cargo. The application-build namespace then
receives the compiled compiler, the prebuilt objects and manifest, a trusted
requirement, the application's `.tes` files, and system C/LLVM build tools.
It does not receive Tessera compiler or runtime source trees or the host home.
Application source is necessarily present during compilation. Rust/Cargo and
`nm` launchers are masked, `PATH` is restricted, CUDA device access and
`/usr/local/cuda` are absent, and `--unshare-all` gives a private network
namespace. The build tools are available under `/usr`; this is not a claim
that every possible Rust or CUDA file under `/usr` has been removed. An
`strace` execve trace checks the actual compiler subprocesses and rejects
Rust/Cargo/CUDA tool invocations and any `nm` invocation.

The test independently inspects each resulting ELF and compares its loader and
direct `DT_NEEDED` entries against the CLI's dependency inventory. A separate
execution namespace mounts only that executable, its loader and the inspected
system libraries; it contains no compiler, build tools, source or runtime
package. A separately compiled probe verifies representative forbidden paths
are absent. There is no device mount in the execution namespace, and it has
its own private network namespace. Negative controls omit the loader and
`libc.so.6` in turn and require the isolated executable to fail to start.

Scalar, vector-output, vector-reduction and ranked-array successes, including zero-depth matrix
products, an untaken division trap, division by zero, integer overflow and
malformed input are compared to the interpreter, including full structured
error JSON. The original `text.tes` fixture runs through both namespaces on
each emitter; all eight frozen inputs and malformed UTF-8/JSON cases compare
status, stdout and stderr to stock in plain and JSON modes. The unsupported
scalar `toByte` operation, ABI-version skew, the old scalar-only
launcher requirement and corrupted launcher objects are rejected before
publishing an executable. The system library
comparison covers direct dependencies, not a recursive closure.

In the recorded local run both backends reported the loader
`/lib64/ld-linux-x86-64.so.2` and direct dependencies `ld-linux-x86-64.so.2`,
`libc.so.6` and `libgcc_s.so.1`. The traced Cranelift build ran `cc`, `as`,
`ld`, `readelf` and GCC's `collect2`; LLVM additionally ran `clang-23`.
These are observations for this host and distribution, not a fixed allowlist
for every supported host.

The gate targets Linux x86-64 glibc only. The tested distribution selects the
`native-launcher-v1` and `cpu-core-v1`; the launcher advertises `text` for the
approved UTF-8 adapter. Optional storage, other runtime adapters and other
platforms are not qualified. Rust CPU remains the default/reference
implementation. The test has not had independent review.

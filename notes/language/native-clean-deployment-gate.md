# Native CPU clean-host deployment gate

`tests/native_distribution_deploy.rs` exercises the actual scalar
`tessera build --backend cranelift` and `--backend llvm` paths against a
prebuilt v1 runtime package with `native-launcher-v1` and the
`native-provider-v1` stdio launcher. The separate
[four-way conformance gate](../../tests/fixtures/native_conformance.md)
compares admitted program behavior against the interpreter and Rust.
The deployment fixtures cover scalar/helper, scalar snapshots, UTF-8,
filtered vector outputs and reduction, ranked transpose/matrix
multiplication, flat sequences, and ordered stdout and stderr.
A second test in the file builds and runs the five contract programs of the
`contracts-effects` coverage row, with every input that stock Rust runs.

On Linux x86-64 GNU with GCC, the [LLVM helper](native-backend-guide.md#build-the-llvm-helper),
`nm` (distribution assembly only), `readelf`, `strace`, bubblewrap and
unprivileged user/network namespaces:

```sh
CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true CUDA_VISIBLE_DEVICES= \
  taskset -c 0-5,7-37,39-63 cargo test --locked --offline --no-default-features \
  --features native-cranelift -j4 --test native_distribution_deploy \
  -- --ignored --nocapture
```

The builds use `--linker builtin`, the default, with no tools at all. Set
`TESSERA_TEST_LINKER` to `auto`, `mold` or `system` to run the gate with that
linker, or to `absent` for `auto` without mold in the build
namespace's tools. The gate checks which linker ran. The same variable
applies to `tests/native_cli.rs`.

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
Rust/Cargo/CUDA tool invocations and any `nm`, `as` or `readelf` invocation.
The build tools contain neither of the last two.

The test independently inspects each resulting ELF and compares its loader and
direct `DT_NEEDED` entries against the CLI's dependency inventory. A separate
execution namespace mounts only that executable, its loader and the inspected
system libraries; it contains no compiler, build tools, source or runtime
package. A separately compiled probe verifies representative forbidden paths
are absent. There is no device mount in the execution namespace, and it has
its own private network namespace. Negative controls omit the loader and
`libc.so.6` in turn and require the isolated executable to fail to start.
Snapshot runs additionally receive a dedicated writable `/captures` directory,
without mounting the compiler, sources or runtime package. The instrumented
scalar executable is built inside the traced application-build namespace.
Capture-off and capture-on are compared with the ordinary isolated executable
for success, lazy evaluation, division failure and integer overflow. The gate
checks capture status, event-to-location references, failure diagnostic,
numeric failure-site presence, and no-clobber behavior. A synthetic older
trusted requirement without the `snapshot` feature is rejected before
publishing an instrumented executable; it is a capability-skew test, not a
historical package binary. If
`TESSERA_OLD_RUNTIME_DISTRIBUTION` names a directory with `requirement.json`
and `runtime/{runtime-manifest.json,cpu-core-v1.o,launcher-v1.o}`, the gate
also copies that actual pre-snapshot package into a separate build namespace.
It requires rejection both with the historical trusted requirement and with
the current trusted requirement, without publishing an executable. The
historical check is explicitly reported as skipped when the variable is unset.
Set the variable when running the command above to require this additional
control. For the local rerun, the supplied package was assembled offline from
revision `840bc645`, before snapshots were added. Its own requirement was rejected
as belonging to a different Tessera build; pairing its manifest and objects
with the current requirement was rejected for identity mismatch. The synthetic
capability test separately reaches the missing-feature check.

Scalar, vector-output, vector-reduction and ranked-array successes, including zero-depth matrix
products, an untaken division trap, division by zero, integer overflow and
malformed input are compared to the interpreter, including full structured
error JSON. The original `text.tes` fixture runs through both namespaces on
each emitter; all eight frozen inputs and malformed UTF-8/JSON cases compare
status, stdout and stderr to stock in plain and JSON modes. The unsupported
scalar `toU8` operation, ABI-version skew, the old scalar-only
launcher requirement and corrupted launcher objects are rejected before
publishing an executable. The system library
comparison covers direct dependencies, not a recursive closure.

For each emitter the gate also traces application compilation with
`--native-effects` and checks the verified launcher and `host_effects`
inventory. The resulting executable runs in the separate namespace. The
interpreter comparison checks explicit grants, committed output, and the
first checked diagnostic. Missing `ordered-values-v18` and corrupted or absent
provider components fail before publishing an executable.

In the recorded local run both ordinary and snapshot artifacts on both
backends reported the loader
`/lib64/ld-linux-x86-64.so.2` and direct dependencies `ld-linux-x86-64.so.2`,
`libc.so.6` and `libgcc_s.so.1` with GNU ld; mold leaves out the first. The
traced Cranelift build ran `cc` twice, for its target and for the link, and
through the second GCC's `collect2` and `ld` or `ld.mold`. LLVM additionally ran
`tessera-llvm` from the runtime package.
These are observations for this host and distribution, not a fixed allowlist
for every supported host.

Distribution assembly uses the Rust toolchain and Cargo, the locked launcher
dependencies, `cc`, assembler, linker, `nm`, and `strip` before isolation.
Application builds need the matching Tessera executable, the trusted
requirement and runtime package, and the user's source. With `--linker auto`,
`mold` or `system` they also need `cc` and a linker. The
package includes the LLVM helper, so no build needs clang. The tested build also
invoked GCC's `collect2`. Running an instrumented artifact needs its inspected
ELF loader and libraries; capture-on additionally needs a writable directory for
a fresh file. No source, Tessera executable, compiler, Cargo or CUDA device
is mounted in that execution namespace, which has a private network namespace.
Capture-off needs no writable capture mount. These observed direct ELF
dependencies do not prove a recursive library
closure or compatibility with other libc versions.

The gate targets Linux x86-64 glibc only. Builds select `cpu-core-v1` and
`native-launcher-v1`, or `native-provider-v1` when ordered stdio is requested.
The distribution advertises `text`, `snapshot`, `array-maps`, `f32-math`, `entry-axes`, `nested-results`, `array-bounds`, `flat-collections`,
`flat-structured`, `flat-text`, `flat-values`, `flat-bytes`, `flat-nested`,
`bytes-extend`, `text-extend`, `text-tokens`, `utf8-lossy`, `bytes-find`, `sha256`, `timestamp-text`, `random-keys`, `random-operations`, `repeated-sites`, `value-text`, `sorted-values`, `rows-match`, `composite-keys`, `schema-codecs`, `rows-grow`, `rows-boxed`, `boxed-members`, `rows-deep`, `element-counts`, `array-cells`, `from-runes`, `bytes-join`, `bytes-pack`, `timestamp-values`, `duration-values`, `named-extents`, `flat-dense`, `flat-shapes`, `io-error-sets`, `bytes-rows` and `ordered-values-v18` for those profiles. Snapshots
are opt-in and require an instrumented artifact and a new writable capture
path. Source-level inspection still requires the Tessera CLI. Optional storage,
other runtime adapters and other platforms are not qualified. The Rust backend remains the reference
implementation. Cranelift is the default on x86-64 GNU/Linux. The test has not had independent review.

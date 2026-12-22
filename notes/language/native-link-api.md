# Native CPU object linker

`tessera::native_link::link(&LinkRequest)` links exactly one generated object,
caller-supplied precompiled launcher object(s), and selected objects from a
validated runtime package. It does not choose or build a launcher and makes no
CLI changes. `LinkRequest` contains:

- `target`: `native_link::TARGET` (`x86_64-unknown-linux-gnu`);
- `cpu_policy`: `CpuPolicy::X86_64Baseline`;
- `emitter_object`, `launcher_objects`, `runtime_directory`;
- `runtime_requirement`: an independently trusted
  `native_link::runtime_package::Requirement` carrying the expected package
  identity, selected components and available system capabilities;
- `destination` and a trusted C linker driver path `cc`;
- `linker`: `LinkerChoice::Auto`, `Mold` or `System`.

For callers that only need package validation/discovery,
`native_link::runtime_package::verified_components(directory, &requirement)`
returns the selected object paths after checking the complete package.

The caller must supply at least one launcher and one runtime component. The
emitter must define a strong global function `tessera_fn_0` and no external
`main`; launcher objects must define exactly one strong global function
`main` and no external `tessera_fn_<decimal>` symbols. Entry functions must
reside in executable sections; hidden definitions are supported. Runtime
objects cannot define external `main` or generated-function symbols. The
linker checks each object is a little-endian x86-64 ELF relocatable, validates
the runtime manifest and all component hashes, checks the C driver's target,
and lets the system linker reject unresolved or conflicting symbols and
unsupported relocations. It checks defined external ELF symbols in-process,
including weak and common names and duplicates in each object. It uses `cc`
and the linker that `cc` runs, but does not invoke `readelf`, `nm`, Rust,
Cargo, CUDA or a network service while linking an application.

`Auto` tries mold only if `ld.mold` is on `PATH`. A link with mold is its own
availability check, so a working mold costs no extra process. If the link
fails, `cc -fuse-ld=mold -Wl,--version` decides what the failure means. If mold
answers, the failure is a link error, and it is returned. If mold does not
answer, `Auto` links again with the system linker and `Mold` returns an error.
mold runs with one thread and without its background process.

The linked file is read in-process, through its program headers, as a loader
would read it. A file with damaged, overlapping or out-of-range headers or
segments is an error. So is an interpreter not named `ld-linux-x86-64.so.2`, or
a missing or executable stack segment.

The returned `LinkReport` contains target, policy, linker, selected runtime component
names, ELF interpreter, and **direct** `DT_NEEDED` shared-library names. It
rejects runtime search paths, audit/filter entries and known direct CUDA/NVIDIA
dependencies. It does not inspect transitive dependencies, validate the C
prototype of symbols, or independently prove the CPU instructions used by an
object. `X86_64Baseline` is the producer's explicit attestation, not an
instruction-set scanner. The supported target and policy are deliberately
narrow; other targets or policies need separate admission and implementation.

The executable is linked and inspected in a temporary directory on the output
filesystem, then atomically installed with a no-clobber hard link. Existing
destination files and symlinks are never replaced, even when linking fails.
The filesystem must support hard links; publication is atomic but no
crash-durability guarantee is made for the directory entry.

As with the runtime package, the manifest, expected identity, input objects
and compiler tools must come from a trusted distribution and remain immutable
during validation and linking. Hashes detect corruption relative to that
manifest, not malicious manifest replacement or concurrent substitution.
The caller owns the security policy for locating and authenticating those
inputs; this API does not silently fall back to a different runtime.

## Verification

```sh
CUDA_VISIBLE_DEVICES= cargo test --locked --no-default-features -j4 --test native_link
CUDA_VISIBLE_DEVICES= cargo test --locked --no-default-features -j4 --test native_link \
  link_and_run_on_clean_cpu_host_without_rust_or_network -- --ignored
CUDA_VISIBLE_DEVICES= cargo test --locked --no-default-features -j4 --lib \
  native_link::tests::links_an_actual_llvm_ssa_object -- --ignored
```

The release gate needs Linux x86-64 GNU, bubblewrap and unprivileged namespaces.
It links and runs a consumer inside a private network/filesystem namespace with
the Rust/Cargo launcher and `nm` masked. Test emitter and launcher objects are independent
C fixtures using the emitter's `tessera_fn_0` word-array convention.
A separately ignored test emits and links a real
LLVM SSA object using the [LLVM helper](native-backend-guide.md#build-the-llvm-helper).

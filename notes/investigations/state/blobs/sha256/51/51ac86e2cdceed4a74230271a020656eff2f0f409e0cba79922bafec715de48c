# Three standalone CPU emitter prototypes

These are experiments, isolated from the production CLI and its dependency
graph. Run on Linux x86-64 from the repository root. The cached dependencies
include Cranelift 0.122.0; omit `--offline` for a first fetch if needed.

```sh
export CARGO_PROFILE_DEV_DEBUG=0
cargo build --offline --locked --bin tessera
cargo build --offline --locked --release --manifest-path performance/backends/Cargo.toml
export PATH="$(rustc --print sysroot)/bin:$PATH" TMPDIR="$PWD/target"
taskset -c 6 python3 performance/backends/run.py > target/results.tsv
python3 performance/backends/summary.py target/results.tsv
```

Choose a permitted logical CPU. The recorded run used CPU 6 on a Threadripper
9970X, Linux 7.3.8, rustc 1.100.1 (LLVM 23.1.5), GCC 16.2.1 and GNU ld 2.47.
The CLI was a debug build without debug info. Generated code used `-O` and
the native CPU. The machine was not isolated from other work.

## What the numbers cover

* `stock` runs the existing Tessera compiler, including frontend, runtime,
  generated Rust and link. Input is Tessera's normal whitespace or JSON.
* `rust`, `clif`, `x64` recognize exactly four frozen sources. Each maps
  to one hand-lowered loop. There is no general parser, optimizer, register
  allocator in the direct emitter, or support for composing those loops.
  Rust emits a small `no_std` function through rustc, Cranelift compiles
  SSA blocks at `speed`, and the direct emitter writes instruction bytes
  and patches branches. Both direct paths package ELF objects in process.
  All three link the same prebuilt C driver via GCC. The driver expects one
  line of trusted input in the trial domain. The text input is a raw record.
  Its caller fixes the separator to comma. No interpreter is linked.
* `build_ms` sums fresh process times for object generation and linking,
  excluding stripping and the one-time cost of building tools and drivers.
  This includes process startup and file I/O. Stock records one combined
  time in the raw emit column. RSS is Linux `wait4` peak in KiB for the
  largest process, not a sum. Stripped sizes exclude shared libraries.
* `short` and `large` include process startup, parsing, computation and
  printing. `kernel_ns` measures only the common-ABI functions on resident
  data, in batches of 32 calls for at least 30 ms per sample. These functions
  return either a value or overflow. They do not preserve the full CLI's
  error source spans, precedence or index. The numeric arrays have 16 or
  65,536 elements. The long record has 8,192 fields. See [protocol](protocol.md)
  and [runner](run.py) for the domain, ordering and differential checks.
* Each build has one discarded warmup. The table contains five-sample
  medians. Retrieve individual samples from [results.tsv](results.tsv).
  A preliminary run inherited Python's peak memory and used a rustc shim.
  Its RSS readings were invalid. The recorded run uses [measure.c](measure.c)
  to fork from a small launcher and resolves rustc directly.

To inspect a kernel, replace `clif` below with `rust` or `x64`:

```sh
performance/backends/target/release/backend-trial clif \
  tests/fixtures/backends/sum-int.tes target/inspect.o
objdump -d target/inspect.o
```

# Patched dependencies

`Cargo.toml` uses these copies in place of the published crates.

## regalloc2 0.12.2

Cranelift's register allocator, from crates.io, under its own `LICENSE`
(Apache-2.0 WITH LLVM-exception). `doc/` and `deny.toml` are left out, and its
`Cargo.toml` allows warnings.

One constant differs, in `src/ion/spill.rs`: `MAX_ATTEMPTS` is unlimited, where
the original is 10. That is how many existing stack slots the allocator tries
before it adds one to the frame. A native Tessera program is often one large
function, so `tstat` had a frame of 15 KB for values that fit in 3 KB.

In a frame over 4 KB, a load can seem to conflict with an earlier store whose
address has the same low 12 bits, in the caller or a helper, and the processor
then waits for the store. That took about a quarter of the time of `tstat` on
quoted fields. Trying every slot did not measurably change build times.

Remove this copy when a version of Cranelift that we use has such a setting.
Upstream's main branch had the same limit on 2026-12-22.

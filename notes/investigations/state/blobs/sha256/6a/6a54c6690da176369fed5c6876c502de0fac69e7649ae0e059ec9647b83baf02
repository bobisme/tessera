# Held-out slice-index trial

- Compare two helper compositions new to `verification/16_compressed_arrays.py`:
  select two irregular ranks then count within the resulting band, and subtract
  closed-band counts in two independently drawn windows. Preserve both count
  fields, the signed difference and request order.
- Freeze the implementation, workload geometry and guard before drawing two
  seeds from the OS. All workload dimensions and the cutoff are specified in
  the runner. No fitting or retuning after reading the measurements. These are
  unseen generated inputs and new compositions of known operations, not a
  blind test on user programs or unrelated workload families.
- The clear Rust plan sorts or filters raw slices. The tuned scan plan uses
  two partial selections with per-worker reusable scratch, or scans the shared
  interval once and the differences separately. All arms validate request
  bounds in order; compare exact answers before collecting timings.
- Compare both complete single-core paths with forced and guarded indexing.
  Separately measure validation, range discovery, conversion to unsigned 16-bit
  offsets, indexing alone and resident queries. Construction and conversion
  include allocation and drop. Report retained vector payload and peak build
  scratch separately from wall time. Do not sum independently measured stages.
- Compare single-core and four-worker query execution separately. Threads are
  scoped and spawned per call; validation and index construction remain serial.
  Use seven rotated rounds for in-process timings and retain min/median/max.
- Measure new process launch (`noop`) and end-to-end text input/output for
  `tail-cold` and `contrast-many` using the first holdout seed, in 11 rotated
  rounds. Expect warm filesystem cache; do not subtract launch latency.
- Report all sampled crossovers including cases where the guard misses. No
  claim of a universal cutoff, generalization to unseen families or speedup
  in the Tessera compiler is warranted.

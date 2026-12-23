# Checks and timings for `--linker builtin`

`src/native_link_finish.rs` finishes native programs without a C toolchain
(bn-2gbg). `tests/native_finish.rs` tests it. These scripts do what does not
belong in the test suite:

- `no_toolchain.py` builds, runs and times programs in a root that has no C
  toolchain.
- `time_builds.py` times whole builds against mold and the system linker.
- `cc_capture.py` keeps every link that the native tests make with a real
  linker. An ignored test then finishes the same objects and compares the two
  results. Its first lines say how to run it.

`notes/investigations/bn-2gbg/` has the comparison that led to this design.

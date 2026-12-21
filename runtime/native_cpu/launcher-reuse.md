# Experimental array staging reuse

Set `TESSERA_NATIVE_REUSE=1` when running a native array executable to opt
in. The default remains fresh staging. This is a launcher-level optimization,
not an SSA ownership proof or a change to the kernel ABI.

The launcher constructs and independently rechecks a schedule against the
decoded array plan. A candidate must be an earlier pointwise output whose
last operand or guard use is strictly before the consuming pointwise kernel.
The result is treated as escaping. Every candidate is consumed at most once.
Input, scalar, sum and pointwise stages are supported; aliases and every
other stage disable reuse for the whole plan. Calls are synchronous and
pointwise roots are private `Vec` allocations, so in this restricted profile
no views, retained owners, or concurrent readers of a candidate exist.

Reuse and fusion (`--native-fusion` at build time) are separately opt-in. If
the decoded launcher contains any
fusion metadata, reuse is refused for the entire plan, including when a
fusion region falls back to unfused execution. Fusion remains enabled. Plans
over 512 boundaries also refuse reuse, bounding the quadratic candidate scan;
both refusals leave the normal execution path intact.

At execution, the old root is removed before kernel arguments are borrowed.
Only an owned vector of exactly the requested length is reused; otherwise the
launcher allocates fresh staging. Kernel inputs remain disjoint from output.
Shape checks, kernel order, and failure reporting are unchanged. This does
not prove equivalence under allocator exhaustion: opting in can avoid an
allocation that would otherwise fail.

For testing, `TESSERA_NATIVE_REUSE_STATS=1` prints successful-run staging
allocation and reuse counts and the owned bytes retained by launcher roots
at rendering to stderr. Counts cover non-empty dense staging allocations,
not input parsing or scalar allocations. A refused plan also reports its
reason. No statistics are emitted on failure.

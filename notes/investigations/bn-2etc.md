# Why did edits lose graph sharing?

**Final.** Case `case-81j`, closed. Conclusion `concl-2dd` was validated
through same-session self-review `rev-3p6`.

The Lean session test failed its sharing assertion (`obs-3c0`). A whitespace-only
edit reproduced the failure without Lean. Node equality included source spans
(`obs-ru3`). Sharing the computation separately restored reuse while preserving
the two revisions' byte offsets (`obs-2tu`).

## Limits

The regression checks node reuse and source positions. It does not measure performance.

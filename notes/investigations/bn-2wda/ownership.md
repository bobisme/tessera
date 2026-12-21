# In-place table updates (bn-r05l): rules fixed before implementation

Change: before mapInsert, mapRemove, storeOptionalEntry, setInsert or
setRemove inside a loop, clear loop slots that are never read again, then
let Arc::make_mut decide whether to reuse or copy the table.

Not covered: sequence appends, jsonPush and slice on loop state, native
builds, and programs run under inspection, limits, flow policy or strict mode.

Checks
* Random loop bodies must match reference execution in every result and
  failure, including programs that keep, return or later read the old table.
* A test build must show that updates really happen in place, and that
  clearing one live slot is caught.

Measurements: integer and string values, fold and tryFold, maps held in
records, at 1,000 to 64,000 distinct keys. Also a loop that keeps every
old version, a map with 8 keys, and the existing word-count program.

Stop or revise on any differing result or failure, or on a repeated
slowdown above 5% for 8-key maps or loops that keep old versions.

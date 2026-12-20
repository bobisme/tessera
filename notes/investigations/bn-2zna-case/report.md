# How well do two ordinary Tessera text codecs round-trip values and identify malformed fields against independent decoders?

**Draft.** Case `case-2l5`, active. Answer `concl-3sd`, candidate. Not final: the answer still needs independent review. Full case: `case/index.html`.

## Summary

Both formats preserved the tested values and reported the expected fields for malformed inputs (`obs-3n1`, `obs-38z`, `obs-284`, `obs-2ol`). The corpus is small and contains no speed measurements.

**What to do:** Keep these formats as library examples while more formats and inputs are tested.

## Findings

### 1. Both readers preserve values and both writers produce canonical text

The word-count test reads five source reports and the five canonical reports. It compares both the map values and emitted text with a serde_json-based decoder and writer.

`target/text-formats-evidence.txt` line 7 (`obs-3n1`):
```text
Word-count reports: 10/10 decoded values and canonical prints match serde_json.
```

The position test compares five sentences and their corresponding typed records with Rust's string splitting and integer parser. The fixtures include both signed 64-bit limits, Unicode names and decomposed text.

`target/text-formats-evidence.txt` line 5 (`obs-38z`):
```text
Position sentences: 5/5 text-to-value and 5/5 value-to-text round trips match Rust.
```

### 2. Malformed fixtures identify a field

The report test compares schema errors with an independent checker built on serde_json. Both JSON parsers reject all four broken inputs. Fixed fixtures separately check Tessera's byte offset, path and error code.

`target/text-formats-evidence.txt` line 9 (`obs-284`):
```text
Word-count errors: 10/10 schema row/fields match the serde_json-based decoder; 4/4 rejected JSON cases match the pinned byte/path/code.
```

The sentence test compares the field with the Rust decoder and the scalar offset and code with fixed fixtures. It also checks invalid names passed to the writer.

`target/text-formats-evidence.txt` line 3 (`obs-2ol`):
```text
Position errors: 12/12 rejected fields match Rust and exact scalar/code fixtures; 2/2 invalid print values identify the offending field.
```

## Limits

- The corpus is small and does not establish complete equivalence or throughput. The report reader uses std.json default limits.
- The word-count writer and reference writer both use serde_json for JSON escaping.
- The reference decoders check acceptance and the field where available. Fixed fixtures check Tessera's exact error offsets and codes.

## What would change this

A fixture within either format that changes value after printing and parsing, or names a different malformed field from the reference, would narrow the finding.

---
Terms: A codec reads and writes a format. Canonical text is the one spelling the writer chooses. A Unicode scalar offset counts Unicode code points, rather than bytes or displayed characters.

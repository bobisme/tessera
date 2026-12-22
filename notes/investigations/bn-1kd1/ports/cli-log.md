# Defects4J: Cli, Codec, Csv, Math

16 bugs examined, 8 accepted. Math was not reached: the eighth bug was Csv 2.
Line counts leave out comments and blank lines.

| Bug | Result | Reason |
|---|---|---|
| Cli 1 | Accepted | `CommandLine.hasOption` and the lookups that share its storage. |
| Cli 2 | Accepted | `PosixParser.burstToken`. |
| Cli 3 | Skipped | `TypeHandler.createNumber`: the buggy version calls `NumberUtils.createNumber` from commons-lang, which is over 80 lines on its own (about 140 with comments). |
| Cli 4 | Accepted | `Parser.checkRequiredOptions`. Third Cli bug, so on to Codec. |
| Codec 1 | Skipped | Lowercasing used the default locale of the process. A pure function has no such setting, and Tessera has no locale-specific casing. |
| Codec 2 | Accepted | `Base64.encode`: 55 lines, plus 11 for `resizeBuf`. |
| Codec 3 | Skipped | `DoubleMetaphone.handleG`: 48 lines, plus 55 for the methods it calls and part of the 60-line result class. |
| Codec 4 | Skipped | The changed default constructor only shows in the output of `encode(byte[])`: 124 lines with the constructor, encoder and length calculation. |
| Codec 5 | Accepted | `Base64.decode`: 44 lines, plus 11 for `resizeBuffer`. |
| Codec 6 | Skipped | `Base64InputStream.read`: the change is a loop over blocking reads from a mutable stream. |
| Codec 7 | Skipped | `encodeBase64String` changes one argument, but needs the whole encoder: over 120 lines, as in Codec 4. |
| Codec 8 | Skipped | Spans `Base64InputStream.read` and reuse of the caller's array as the buffer, which needs a mutable stream and shared arrays. |
| Codec 9 | Skipped | `encodeBase64` with a size limit needs the length calculation and the whole encoder: over 100 lines. |
| Codec 10 | Accepted | `Caverphone.caverphone`: 65 lines. Third Codec bug, so on to Csv. |
| Csv 1 | Accepted | `ExtendedBufferedReader.read`. |
| Csv 2 | Accepted | `CSVRecord.get(String)`. Eighth bug, so stopped. |

## Test choices

- Several upstream tests run a whole parser or stream. Their ports pass the
  function the input it would receive. `meta.json` says so for each bug.
- Csv 1: three assertions in `testReadLookahead1`, and `testReadChar`, are left
  out. They assert the old line count and fail on the fixed code. Upstream marks
  them "will need fixing for CSV-75" and changed them in a later commit.
- Tests that use random data are left out.

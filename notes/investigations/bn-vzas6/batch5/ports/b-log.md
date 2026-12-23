# Bugs examined, list b

Stopped after 6 accepted; 18 of the 21 bugs in the list were examined.

| # | Bug | Decision |
|---|---|---|
| 1 | assertj-vavr-f4d7f276 | `library`: `usingElementComparator` stores comparison objects of AssertJ in an assertion object and returns that object. |
| 2 | aws-java-nio-spi-for-s3-ea1044d5 | accepted: `getRootDirectories` |
| 3 | aws-java-nio-spi-for-s3-8ae86f85 | `size`: `toUri` is about 25 lines, but needs `toRealPath`, `normalize`, `getPath`, the path iterator, `getFileName` and most of `PosixLikePathRepresentation`: about 170 lines. |
| 4 | whatsapp-business-java-api-362caf5e | `library`: the fix adds a Jackson annotation to a record without a body. |
| 5 | whatsapp-business-java-api-fd321cb6 | `library`: a protected constructor without arguments that only Jackson calls. |
| 6 | cloudsimplus-61c8b942 | `effects`: a constructor that reads mutable static defaults and sets up a mutable simulation host. |
| 7 | openapi-to-plantuml-77334086 | `size`: `toPlantUml` with `toPlantUmlInner` and helpers is about 160 lines, plus the model classes. |
| 8 | EvalEx-7c39c547 | accepted: `parseNumberLiteral` |
| 9 | markedj-2dce74e1 | accepted: the rule `br` (`INLINE_BR` applied by `FindFirstRule.exec`). The fix changed a pattern, not a method. |
| 10 | jwarc-e00ce46c | `size`: `encode` with its four helpers is about 140 lines. It also uses the Jackson streaming parser. |
| 11 | jwarc-62dffb16 | `size`: a generated Ragel state machine of several hundred lines with its tables. |
| 12 | jwarc-d47a479c | accepted: `encodeFormBody`, about 80 lines with its helpers |
| 13 | jwarc-6c7083b7 | `size`: the same generated `parse`. The other changed functions only call a warning handler or write records (`effects`). |
| 14 | ByteSkript-1dce2997 | `effects`: prints to a stream while compiling. |
| 15 | ari-proxy-610e9b67 | `effects`: `registerCallContext` sends a message to an actor. Judged from the patch in the list, because the repository can no longer be cloned. |
| 16 | urnlib-106be8d1 | accepted: `initialToString` |
| 17 | salespoint-85a764f8 | `effects`: `add` reads and writes a database and reads the clock. |
| 18 | dataframe-ec-12af9919 | accepted: `asStringLiteral` |

Not examined, because six were accepted: dataframe-ec-e9eb4dbe, database-engine-8314bfde, database-engine-c5f961f2.

| Decision | Count |
|---|---|
| accepted | 6 |
| `size` | 5 |
| `effects` | 4 |
| `library` | 3 |
| `language` | 0 |

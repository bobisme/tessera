# List a

13 bugs examined, in the order of the list. 6 accepted, so the rest was not examined.

| # | Bug | Result | Why |
|---|---|---|---|
| 1 | adr-j-7fe616c5 | accepted | `highestIndex`, on the file names instead of the directory |
| 2 | event-ruler-68481127 | `library` | The change is inside a rule compiler that reads tokens from a Jackson `JsonParser` and reports its positions |
| 3 | chesslib-cf68677e | `size` | `loadNextGame` with `addProperty` alone is over 150 lines, and needs the classes for games, rounds, players and time controls |
| 4 | dotenv-java-bbfbcfa6 | accepted | `DotenvParser.parse`; the fix changed its regular expression |
| 5 | cucumber-reporting-f11e9867 | `effects` | `prepareReport` puts two values in a shared Velocity context |
| 6 | graphql-java-annotations-183752ce | accepted | `castToBoolean`; the functions before it in the patch build schema objects by reflection |
| 7 | reasonml-idea-plugin-f665f0fc | `library` | `parseEq` marks nodes in the PSI builder of IntelliJ |
| 8 | reasonml-idea-plugin-69749af0 | `library` | The same for OCaml |
| 9 | reasonml-idea-plugin-11d991db | `library` | Tree view of PSI elements of IntelliJ, and the same parser |
| 10 | JSONata4Java-1485a41c | accepted | `OrderByOperator.orderBy` |
| 11 | Simple-DSL-7d81cd9e | accepted | `addValue` |
| 12 | Simple-DSL-81182e58 | `size` | `RepeatingGroupArgumentProcessor.consume` has about 65 lines and needs about 90 more of helpers |
| 13 | java-solutions-8d81307e | accepted | `calculateSpans` |

No bug was skipped for `language`.

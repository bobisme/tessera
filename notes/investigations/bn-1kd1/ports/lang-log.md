# Defects4J Lang

Examined IDs 1 to 19 in order. Accepted 8, skipped 11, then stopped at the limit of 8.

| ID | Result | Reason |
|---|---|---|
| 1 | skipped | `NumberUtils.createNumber` is about 170 lines before its helpers. |
| 2 | skipped | Deprecated in Defects4J (`JVM8.Not.Reproducible`), so it is not in `active-bugs.csv`. |
| 3 | skipped | `NumberUtils.createNumber` is about 165 lines before its helpers. |
| 4 | skipped | `LookupTranslator`: the lookup failed only when key and input were different Java classes with the same text. As values they are equal, so both versions would port to the same code. |
| 5 | accepted | `LocaleUtils.toLocale` |
| 6 | accepted | `CharSequenceTranslator.translate` |
| 7 | skipped | `NumberUtils.createNumber` is about 150 lines before its helpers. |
| 8 | accepted | `FastDatePrinter.TimeZoneNameRule.appendTo` |
| 9 | skipped | `FastDateParser.init` needs `getStrategy` and the strategy classes, well over 80 lines, and a regular expression matcher. |
| 10 | accepted | `FastDateParser.escapeRegex` |
| 11 | accepted | `RandomStringUtils.random` |
| 12 | accepted | `RandomStringUtils.random` |
| 13 | skipped | `SerializationUtils` resolves classes through JVM class loaders, which is not a function on values. |
| 14 | skipped | `StringUtils.equals`: the result was wrong only for different Java classes with the same text. As values they are equal, so both versions would port to the same code. |
| 15 | skipped | `TypeUtils.isAssignable` and `getTypeArguments` work on Java reflection types and need far more than 80 lines of helpers. |
| 16 | skipped | `NumberUtils.createNumber` is about 150 lines before its helpers. |
| 17 | accepted | `CharSequenceTranslator.translate` |
| 18 | skipped | Deprecated in Defects4J (`JVM11.Not.Repoducible`), so it is not in `active-bugs.csv`. |
| 19 | accepted | `NumericEntityUnescaper.translate` |

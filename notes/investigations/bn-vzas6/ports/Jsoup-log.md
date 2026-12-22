# Defects4J: Jsoup, JacksonCore, Time

Stopped after six accepted. Nine bugs examined. Time was not reached.

| Bug | Function | Outcome |
|---|---|---|
| Jsoup-1 | `Document.normalise(Element)` | Accepted |
| Jsoup-2 | `Parser.parseStartTag` | `size`: over 100 lines with `parseAttribute`, `addChildToParent`, the stack helpers and `TokenQueue` |
| Jsoup-3 | `Tag.canContain`, `Parser.stackHasValidParent` | Accepted. The fix also changed `addChildToParent`, `append`, `prepend` and `wrap`, which are too long with the parser they call |
| Jsoup-4 | `Entities.unescape` | Accepted. Third for this project |
| JacksonCore-1 | `TextBuffer.contentsAsDecimal`, `NumberInput.parseBigDecimal` | `library`: needs arbitrary-precision decimals (`BigDecimal`) |
| JacksonCore-2 | `_parseNumber`, `_verifyRootSpace` in both JSON parsers | `effects`: moves the cursor of a stream reader and loads more input. The number functions are also over 80 lines |
| JacksonCore-3 | `UTF8StreamJsonParser` constructor | `effects`: sets the starting state of a stream reader |
| JacksonCore-4 | `TextBuffer.expandCurrentSegment` | Accepted |
| JacksonCore-5 | `JsonPointer._parseIndex` | Accepted |
| JacksonCore-6 | `JsonPointer._parseIndex` | Accepted. Same function as JacksonCore-5, with a new rule for leading zeros |

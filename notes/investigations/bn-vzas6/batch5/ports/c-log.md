# Bugs examined, in order (list c)

Stopped after the sixth accepted port. 11 examined: 6 accepted, 2 `effects`, 3 `size`, 0 `library`, 0 `language`.

| Bug | Decision | Function and reason |
|---|---|---|
| ConfigMe-7bf10c51 | accepted | `PropertyListBuilder.add`, with `create` for its tests |
| ConfigMe-aa91a6b3 | accepted | `CommentsConfiguration.setComment` |
| lsp4intellij-8b03edde | `effects` | `FileUtils.VFSToURI` and `pathToUri` call `File.toURI`, which reads the current directory and asks the file system whether the path is a directory |
| rcv-688920f2 | `effects` | Every changed function writes files or marks them read-only (`Logger`, `ResultsWriter`) |
| rcv-c80e6272 | `size` | `ResultsWriter.generateSummarySpreadsheet` is about 180 lines without helpers; it also writes a file |
| rcv-076f75e2 | `size` | `Tabulator.identifyWinners` is about 100 lines, and needs `selectWinners` and the class `Tiebreak` |
| crawler-commons-2c2cb3bf | `size` | `SimpleRobotRulesParser.parseContent` is about 150 lines, and needs the tokenizer and a handler for each directive |
| word-wrap-e59eedf0 | accepted | `Builder.includeExtraWordChars` |
| Leetcode-2110c6b0 | accepted | `_235.Solution1.lowestCommonAncestor` |
| nbvcxz-ee8d5c62 | accepted | `DictionaryMatcher.match`, first in the patch, is about 145 lines without helpers. The next, `ConfigurationBuilder.getDefaultMaxLength`, qualifies: it returns a constant |
| ensembler-60ec3bf0 | accepted | `Ensemble.joinAsSpectator` |

Notes on the selection:

- In nbvcxz-ee8d5c62 the rule "take the first one that qualifies" selects a constant. The third function of that patch, the constructor of `Dictionary`, would have told more. I did not port it.
- In word-wrap-e59eedf0 the function qualifies, but its tests call `wrap`, which with its helpers is over the limit. The port checks the set of characters instead of wrapped text.

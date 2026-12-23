# Eslint, Closure, JacksonXml

14 bugs examined, 6 accepted, 8 skipped: 7 `size`, 1 `effects`. The walk stopped at the sixth accepted port.

Rules and functions that only look at a syntax tree count as pure functions on variants. The tree is then an input, and the parser is not needed.

| Bug | Function | Outcome |
|---|---|---|
| Eslint 1 | `CallExpression` in no-obj-calls | accepted |
| Eslint 2 | `checkIndentInFunctionBlock` in indent | `size`: about 130 lines with `getNodeIndent`, `checkNodesIndent`, `checkLastNodeLineIndent`, `isNodeFirstInLine` and `report`. It also needs the token list. |
| Eslint 3 | `hasNonLiteral` in prefer-template | accepted |
| Eslint 4 | `Property` in no-dupe-keys | accepted |
| Closure 1 | `removeUnreferencedFunctionArgs` | `size`: it needs `CallSiteOptimizer`. It also edits the shared tree. |
| Closure 2 | `checkInterfaceConflictProperties` | `size`: it needs `isEquivalentTo`, which compares union, function, record and named types. |
| Closure 3 | `canInline` | `size`: over 100 lines before its helpers for side effects and control flow. |
| Closure 4 | `resolveInternal` in NamedType | `effects`: it updates the type and the shared type registry. |
| Closure 5 | `isInlinableObject` | `size`: about 100 lines before its helpers. |
| Closure 6 | `expectCanAssignTo`, `expectCanAssignToPropertyOf` | `size`: they need `canAssignTo`, the whole subtype relation. They also add to a shared list of mismatches. |
| Closure 7 | `caseObjectType` | `size`: it needs `getGreatestSubtype` and `isSubtype`. |
| Closure 8 | `canBeRedeclared` | accepted |
| Closure 9 | `normalizeSourceName` | accepted |
| Closure 10 | `mayBeString` | accepted |

JacksonXml was not reached. Nothing was judged there, although I read its six patches before the limit was known to apply.

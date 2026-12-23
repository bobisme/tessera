# Defects4J: Lang, Mockito, Closure

8 examined, 6 accepted, 2 skipped (both `size`). Stopped at 6 accepted, so Closure was not reached.

| Bug | Result | Note |
|---|---|---|
| Lang 1 | `size` | `createNumber` alone is about 140 lines, before its helpers |
| Lang 3 | `size` | The same function |
| Lang 4 | accepted | `LookupTranslator` constructor and `translate` |
| Lang 5 | accepted | `LocaleUtils.toLocale` |
| Lang 6 | accepted | `CharSequenceTranslator.translate`. Lang reached its limit of 3 |
| Mockito 1 | accepted | `InvocationMatcher.captureArgumentsFrom` |
| Mockito 2 | accepted | `Timer` constructor and `validateInput` |
| Mockito 3 | accepted | `captureArgumentsFrom` and `uniqueMatcherSet`. The same method as Mockito 1, after the next fix |

Active IDs only: Defects4J no longer lists Lang 2.

Judgment calls: Lang 4 and Lang 6 write to a `Writer`, and Mockito 1 and 3 append to captor objects.
I accepted them because that output can be returned as a value. A stricter reader could call them `effects`.
Mockito 2 is a class about time, but the function that the fix changed only checks a number.

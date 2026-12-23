# Defects4J: Codec, JacksonDatabind, JacksonXml

Examined 21 bugs and accepted 6, the limit. JacksonXml was not reached.

| Bug | Result | Function and reason |
|---|---|---|
| Codec-1 | accepted | `Caverphone.caverphone`, the first of the functions changed |
| Codec-2 | accepted | `Base64.encode(byte[], int, int)`, as a state passed from call to call |
| Codec-3 | size | `DoubleMetaphone.handleG`: 52 lines, 30 more in `handleGH`, plus the result type and text helpers |
| Codec-4 | accepted | `Base64()` and the constructors it calls |
| JacksonDatabind-1 | effects | `BeanPropertyWriter.serializeAsColumn` writes to a generator |
| JacksonDatabind-2 | effects | `TokenBuffer.writeObject` and `writeTree` change a shared buffer |
| JacksonDatabind-3 | effects | `StringArrayDeserializer.deserialize` reads a parser shared with the caller |
| JacksonDatabind-4 | effects | the same function, error wrapping |
| JacksonDatabind-5 | library | `AnnotatedClass._addMethodMixIns` needs Java reflection |
| JacksonDatabind-6 | library | `StdDateFormat.parseAsISO8601` ends in a date parser |
| JacksonDatabind-7 | effects | `TokenBuffer.deserialize` moves a parser and fills a buffer |
| JacksonDatabind-8 | library | `CreatorCollector.verifyNonDup` needs Java reflection (`isAssignableFrom`) |
| JacksonDatabind-9 | effects | `StdKeySerializer.serialize` writes to a generator |
| JacksonDatabind-10 | effects | `AnyGetterWriter.getAndSerialize` writes to a generator |
| JacksonDatabind-11 | library | `TypeFactory._fromVariable` resolves Java type variables |
| JacksonDatabind-12 | accepted | `MapDeserializer.isCachable` |
| JacksonDatabind-13 | effects | `findObjectId` and `deserializeSetAndReturn` change a table and a bean |
| JacksonDatabind-14 | effects | `ObjectReader._findTreeDeserializer` fills a cache shared between threads |
| JacksonDatabind-15 | effects | `StdDelegatingSerializer.serialize` writes to a generator. The fix also adds the one-line `isJavaLangObject`, which I did not count as the fixed function |
| JacksonDatabind-16 | accepted | `AnnotationMap._add` |
| JacksonDatabind-17 | accepted | `DefaultTypeResolverBuilder.useForType` |

Totals: 6 accepted, 10 `effects`, 4 `library`, 1 `size`, 0 `language`.

## Inputs that no test covers

- Codec-1: 6,010 words agree with a Python version that takes its rules from the Java source.
- Codec-2: 600 random runs (line lengths -1 to 76, three separators, both alphabets, with and without reading between pieces) agree with a Python version that I wrote from the Java.
- The other four: one to five further inputs each, compared by reading the Java.

## Seen outside the ports

- `if c then ⟨a: 1 ∥ b: 2⟩ else ⟨a: 3 ∥ b: 4⟩` fails with `operation does not accept a product`. So does one such arm beside a name. Names and record updates (`⟨r ∥ b: 2⟩`) work in both arms. I met this in a scratch program and used `match`.
- `tessera fmt` moves the bracket that closes a multi-line list to column one. The parser refuses that, so formatting breaks a working file.

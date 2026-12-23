# Bugs examined from list d

Stopped after 6 accepted. 11 were examined.

| # | Bug | Result | Function and reason |
|---|---|---|---|
| 1 | aws-secretsmanager-jdbc-d25e52d6 | accepted | `constructUrlFromEndpointPortDatabase` |
| 2 | beanshell-7a60a06b | `size` | `Reflect.getMethod` and the changed methods of `This` look up and run a scripted method, so they need the namespace classes and the interpreter. |
| 3 | beanshell-f345606a | `language` | `Operators.arbitraryObjectsBinaryOperation`. The fix decides whether two equal strings are the same object. Tessera values have no identity. See `attempt.tes`. |
| 4 | cbor-java-cabd70d0 | accepted | `SpecialType.ofByte`. `SpecialDecoder.decode` and `SpecialEncoder.encode` come first in the patch, but read and write a shared stream (`effects`). |
| 5 | crowdin-api-client-java-f0f22b2b | `library` | The fix changes a date format given to the Jackson JSON library. |
| 6 | jaxb-xew-plugin-f4893513 | `library` | `moveClassLevelUp` changes private fields of the XJC code model in place. |
| 7 | jansi-58260c6c | `size` | `AnsiRenderer.render` needs the `Code`, `Color` and `Attribute` tables and the escape writer of `Ansi`. `AnsiRenderer` alone has 152 lines of code. |
| 8 | common-custom-user-data-gradle-plugin-982c7798 | accepted | `Utils.toWebRepoUri` |
| 9 | solarpositioning-79c00443 | accepted | `Grena3.calculateSolarPosition` |
| 10 | solarpositioning-4d35aecb | accepted | `DeltaT.estimate` |
| 11 | frigga-126b52a5 | accepted | `AppVersion.parseName` |

Not examined: grammaticus cdf67a1a, spring-guice ce15b8e5, the four of TheAlgorithms/Java, nfe 67518e14.

Mistake: I once ran `tessera fmt`, `check` and `test` with the pattern `*-*/*.tes` in `ports/`, which
included the ports of other agents. `fmt` may have changed the layout of their files. I read none of them.

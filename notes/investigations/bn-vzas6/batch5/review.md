# Review of 24 ports to Tessera and to Python

The labels are in `review.json`. The programs behind them are in `scratch/`; `scratch/build.py` holds the labels, writes the JSON and prints the counts below.

All 48 ports pass their own tests. I compared the ports with each other, or with a model that I wrote from the Java source, on inputs that their tests do not cover. I did not run any Java, so every statement about the original comes from reading.

## Counts

| | Tessera | Python |
|---|---|---|
| Recorded by the authors | 27 | 33 |
| Added by me | 7 | 0 |
| `genuine`, large | 16 | 9 |
| `genuine`, small | 14 | 18 |
| `avoidable`, large | 3 | 0 |
| `avoidable`, small | 1 | 1 |
| `not-a-workaround` | 0 | 5 |
| Total | 34 | 33 |
| `genuine` and `java_only`, large | 5 | 4 |
| `genuine` and `java_only`, small | 0 | 9 |

| Kind of the genuine ones | Tessera large | Tessera small | Python large | Python small |
|---|---|---|---|---|
| `library` | 14 | 5 | 9 | 11 |
| `language` | 1 | 9 | 0 | 5 |
| `tool` | 1 | 0 | 0 | 2 |

## Ports with at least one genuine large workaround

| List | Tessera | Python |
|---|---|---|
| All | **7**: JSONata4Java, Simple-DSL, common-custom-user-data, dotenv-java, jwarc, solarpositioning-4d35aecb, solarpositioning-79c00443 | **8**: JSONata4Java, Simple-DSL, common-custom-user-data, jwarc, solarpositioning-4d35aecb, solarpositioning-79c00443, urnlib, word-wrap |
| Without `java_only` | **5**: JSONata4Java, common-custom-user-data, jwarc, solarpositioning-4d35aecb, solarpositioning-79c00443 | **4**: common-custom-user-data, solarpositioning-4d35aecb, urnlib, word-wrap |
| Also without extra scope | **5**: the same | **2**: common-custom-user-data, solarpositioning-4d35aecb |

## Skips

All 29 labels are right: 12 `size`, 9 `library`, 7 `effects`, 1 `language`. I found no `language` skip hidden behind another reason. The one `language` skip, beanshell-f345606a, is about whether two equal strings are the same object, which no Tessera value can show.

## Unfaithful ports

Each of these has one difference that the author did not list. All three need unusual input.

| Port | Input | Port gives | Original gives |
|---|---|---|---|
| Tessera, common-custom-user-data | `git@a:b@github.com/x/y` | `https://a:b@github.com/x/y` | Nothing: `java.net.URI` puts a host with `:` in brackets and then refuses it |
| Tessera, dotenv-java | `a=b # c<U+2028>d` | An entry | A malformed line: `.` in Java does not match U+2028, U+2029 or U+0085. The Python port lists the same difference |
| Python, jwarc | `%41%ED%A0%80` | `%edA%a0%80` | `%ed%a0%80A`: Java reports an encoded surrogate as one malformed part of three bytes |

## Labels I changed

### Tessera

| Port | Workaround | Author | Mine | Why |
|---|---|---|---|---|
| Leetcode | `valueOf` | not recorded | avoidable, large | Matching on `(root, p, q)` reads all values (`lca.tes`) |
| java-solutions | tuple parameters | small | avoidable, small | A lambda in the fold takes the tuples apart (`spans.tes`) |
| markedj | look-ahead | large | avoidable, large | "Not only white space follows" is `\s*\S`, so one pattern is enough (`br_exact.tes`) |
| solarpositioning-4d35aecb | `near` helper for tests | large | avoidable, large | `assertNear(getOr(...), ...)` works in a test block and shows the number (`near5.tes`) |
| solarpositioning-4d35aecb | `polynomial` | not recorded | genuine, large | Missing in the library; the Python author recorded the same |
| jwarc | loop instead of recursion | small | genuine, large | It adds the type `Parts` and the function `decodePart` |
| Simple-DSL | `split` | small | genuine, large, `java_only` | The author recorded one missing function, but the port adds a function of its own |
| JSONata4Java | `compareValues` | not recorded | genuine, large | There is no three-way comparison |
| JSONata4Java | `get` | not recorded | genuine, large | `std.json` exports no way to read a field |
| adr-j | `getOr(parseInt(...), 0)` | not recorded | genuine, small | The fallback never runs |
| dotenv-java, markedj | doubled backslashes | not recorded | genuine, small | There are no raw strings; the author of common-custom-user-data recorded the same |

### Python

| Port | Workaround | Author | Mine | Why |
|---|---|---|---|---|
| ConfigMe-7bf10c51 | `Property[Any]` | small | not a workaround | The ordinary form |
| ConfigMe-7bf10c51 | exact error message | small | avoidable, small | `assertRaisesRegex` with `re.escape` between `\A` and `\Z` is exact |
| ConfigMe-aa91a6b3 | `None` as default | small | not a workaround | The ordinary form |
| ConfigMe-aa91a6b3 | `RuntimeError` | small | not a workaround | The ordinary form |
| Simple-DSL | `', '.join` in a message | small | not a workaround | The ordinary form; the Tessera port does the same |
| adr-j | doubled braces | small | not a workaround | The ordinary escape in an f-string |

I looked for unrecorded workarounds in Python in the same way and found none.

## Scope

15 pairs cover the same part. In the other 9 the Python port covers more; Tessera never does.

| Pair | What Python adds | Workarounds only from that |
|---|---|---|
| aws-java-nio-spi-for-s3 | Building and trimming a path | `strip` |
| ensembler | Accepting, declining, limit and state | Parameterized tests |
| word-wrap | The whole wrapping algorithm | The list of white space (large) |
| urnlib | The whole class | All three, one of them large |
| solarpositioning-79c00443 | Time zones and optional parameters | The check for a time zone |
| ConfigMe-aa91a6b3 | A constructor with a map, `getAllComments` | The default value (not a workaround) |
| dotenv-java, adr-j, Leetcode | Reader, directory, builder of trees | None |

## What I am unsure of

- **The three differences from Java** rest on my knowledge of `java.net.URI`, `java.util.regex` and the UTF-8 decoder, not on a run.
- **solarpositioning-4d35aecb, both languages.** The original writes its powers out. Both authors chose a polynomial function, so it may be their style and not a gap. Without it, Tessera has no genuine large entry there and drops to 6, 4 and 4 ports. Python keeps `YearMonth`, but plain year and month parameters, as in Tessera, would avoid that type too; without both, Python drops to 7, 3 and 1.
- **jwarc in Python.** I marked `decode_utf8_or_escape` as `java_only`, because one registered error handler does the job once the odd order of the original is dropped. If a global handler does not count as a good way, the last two Python lists grow by one, to 5 and 3.
- **JSONata4Java in Tessera.** A fold of `sortBy` replaces the insertion sort if every object has every field. It fails the rule for missing fields (`obm.tes`), so I kept `genuine`. `compareValues` follows from the same gap, but `get` would keep the port in the lists.
- **markedj in Tessera.** The pattern that also copies Java's rule for `$` is long. The short one, `\s*\S`, differs only at U+0085, U+2028 and U+2029.
- **The definition of cost.** Any added function counts as large. That makes `toRadians`, a function of one line, as large as Base64, and a constant such as `_TRIMMED` in Python small where the same rule in Tessera is a function and large. This affects the Tessera counts more than the Python ones.
- **ari-proxy.** The repository is gone, so I judged that skip from its patch.

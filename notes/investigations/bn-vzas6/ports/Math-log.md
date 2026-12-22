# Defects4J: Math, Compress, Gson

| Bug | Function | Outcome |
|---|---|---|
| Math-1 | `Fraction(double, double, int, int)` | accepted |
| Math-2 | `HypergeometricDistribution.getNumericalMean` | accepted |
| Math-3 | `MathArrays.linearCombination` | accepted; third for Math |
| Compress-1 | `CpioArchiveOutputStream.close` | skipped, `effects`: closes an output stream |
| Compress-2 | `ArArchiveInputStream.getNextArEntry`, `read` | skipped, `effects`: reads a shared input stream |
| Compress-3 | `TarArchiveOutputStream.finish` | skipped, `effects`: writes to a stream and tracks its state |
| Compress-4 | `close` of three archive streams, `ChangeSetPerformer.perform` | skipped, `effects`: writes and closes streams |
| Compress-5 | `ZipArchiveInputStream.read` | skipped, `effects`: reads a shared input stream |
| Compress-6 | `ZipArchiveEntry.equals` | accepted |
| Compress-7 | `TarUtils.parseName` | accepted |
| Compress-8 | `TarUtils.parseOctal` | accepted; sixth overall, so the walk stops |

Examined 11: 6 accepted, 5 skipped for `effects`. No Gson bug was reached.

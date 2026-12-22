# Defects4J: Time, Chart, JacksonDatabind

| # | Bug | Function after the fix | Result |
|---|---|---|---|
| 1 | Time-1 | `Partial(types, values, chronology)` | accepted; `chronology.validate` is a function parameter |
| 2 | Time-2 | `Partial.with` and the constructor | `size`: `with` (about 45 lines) calls the constructor (about 57), over 80 together |
| 3 | Time-3 | `MutableDateTime.add` and its variants | `library`: each only calls a calendar field of the chronology |
| 4 | Time-4 | `Partial.with` | `size`: same function and helper as Time-2 |
| 5 | Time-5 | `Period.normalizedStandard` | accepted |
| 6 | Time-6 | `GJChronology.getInstance` and the cutover fields' `add` | `library`: needs the Gregorian and Julian calendars |
| 7 | Time-7 | `DateTimeFormatter.parseInto` | `library`: needs the date parser |
| 8 | Time-8 | `DateTimeZone.forOffsetHoursMinutes` | accepted; third for this project, so the walk moves to Chart |
| 9 | Chart-1 | `AbstractCategoryItemRenderer.getLegendItems` | `library`: builds legend entries from the plot's shapes, paints and strokes |
| 10 | Chart-2 | `DatasetUtilities.iterateDomainBounds` and `iterateRangeBounds` | accepted; the fix changed both |
| 11 | Chart-3 | `TimeSeries.createCopy(int, int)` | `size`: 27 lines, and `add` with its bounds and aging helpers brings it to about 165 |
| 12 | Chart-4 | `XYPlot.getDataRange` | `library`: works on the plot's axes, renderers and annotations |
| 13 | Chart-5 | `XYSeries.addOrUpdate` | `size`: 41 lines, with `add` (49) and `indexOf` (14) |
| 14 | Chart-6 | `ShapeList.equals` | `library`: compares Java2D shapes |
| 15 | Chart-7 | `TimePeriodValues.updateBounds` | accepted; 79 lines |
| 16 | Chart-8 | `Week(Date, TimeZone)` | `library`: needs a calendar with time zones and locales |
| 17 | Chart-9 | `TimeSeries.createCopy(RegularTimePeriod, RegularTimePeriod)` | `size`: 39 lines, and it calls the copy by index and `add`, as in Chart-3 |
| 18 | Chart-10 | `StandardToolTipTagFragmentGenerator.generateToolTipFragment` | accepted; sixth in all, so the walk stops here |

18 examined, 6 accepted, 5 skipped for `size`, 7 for `library`, none for `effects` or `language`. JacksonDatabind was not reached.

The Chart sources come from the GitHub mirror of JFreeChart. Defects4J names Subversion revisions, so each commit was found by the code that its patch adds.

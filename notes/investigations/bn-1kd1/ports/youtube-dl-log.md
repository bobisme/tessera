# BugsInPy: youtube-dl

The walk stopped at 8 accepted bugs, after 13 examined. thefuck and httpie were not reached.

| Bug | Result | Reason |
|---|---|---|
| 1 | Accepted | `_match_one`: boolean fields. About 87 nonblank lines without the unit table's data rows, so slightly over the limit. |
| 2 | Skipped | `_parse_mpd_formats` is 285 lines and reads XML. |
| 3 | Accepted | `unescapeHTML`: entity pattern crosses an ampersand. |
| 4 | Skipped | The changed `JSInterpreter.interpret_expression` is about 150 lines, with more helpers. |
| 5 | Skipped | `unified_timestamp` with `extract_timezone` and the date format tables is about 90 lines, and it also needs `strptime` and `email.utils.parsedate_tz` from the standard library. |
| 6 | Accepted | `parse_dfxp_time_expr`, `dfxp2srt`: missing and invalid times. |
| 7 | Accepted | `js_to_json`: escaped single quotes in a double-quoted string. |
| 8 | Skipped | The change is in a parser nested in `build_format_selector`, a method of about 215 lines that all its upstream tests go through. The parser alone, with its token iterator, is about 75 lines, but it calls itself, and recursive calls are rejected. See below. |
| 9 | Skipped | The same nested parser as 8, for the same reasons. |
| 10 | Accepted | `js_to_json`: escapes accepted in strings. |
| 11 | Accepted | `str_to_int`: integer argument. |
| 12 | Accepted | `_build_format_filter`: negated string operators. |
| 13 | Accepted | `urljoin`: schemes other than http. |

8 and 9 are judgment calls. The parser could be written with an explicit stack of frames, which would not keep the original structure, and no upstream test checks its result directly. I did not attempt that port.

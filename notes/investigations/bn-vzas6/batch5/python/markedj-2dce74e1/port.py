"""Port of markedj `Grammer.INLINE_BR` with `FindFirstRule.exec`."""

import re
import unittest

# A hard line break: two spaces or a backslash at the end of a line, with more text to follow.
# Java's `$` also matches before a final U+0085, U+2028 or U+2029.
INLINE_BR = re.compile(r"^( {2,}|\\)\n(?!\s*[\x85\u2028\u2029]?\z)", re.ASCII)


def find_first(rule: re.Pattern[str], src: str) -> list[str | None]:
    """The first match and its groups, or an empty list."""
    match = rule.search(src)
    return [match[0], *match.groups()] if match else []


class MarkedTest(unittest.TestCase):
    """The upstream tests render a document; here the rule sees the text after "Line 1"."""

    def test_hard_line_break_with_spaces(self) -> None:
        self.assertEqual(find_first(INLINE_BR, "  \nLine 2"), ["  \n", "  "])

    def test_hard_line_break_with_backslash(self) -> None:
        self.assertEqual(find_first(INLINE_BR, "\\\nLine 2"), ["\\\n", "\\"])


if __name__ == "__main__":
    unittest.main()

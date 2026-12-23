"""Port of word-wrap's WordWrap.Builder, for include_extra_word_chars."""

import unittest
from collections.abc import Callable, Set
from string import punctuation
from typing import Self

SPECIAL_WORD_CHARS_SET_DEFAULT = frozenset("\"'\u2018\u2019\u201c\u201d?./!,;:_")

# What Java's Character.isWhitespace accepts. str.isspace and str.strip also
# take U+0085 and the no-break spaces.
WHITESPACE = (
    "\t\n\v\f\r\x1c\x1d\x1e\x1f \u1680\u2000\u2001\u2002\u2003\u2004\u2005\u2006"
    "\u2008\u2009\u200a\u2028\u2029\u205f\u3000"
)


class Builder:
    """Collects the parameters of a word wrap by method chaining."""

    def __init__(self, text: str) -> None:
        self._text = text
        self._max_width: float = 80
        self._string_width: Callable[[str], float] = len
        self._extra_word_chars: Set[str] = SPECIAL_WORD_CHARS_SET_DEFAULT
        self._new_line = "\n"
        self._insert_hyphens = True
        self._break_words = True

    def max_width(self, max_width: float) -> Self:
        if not max_width > 0:
            raise ValueError("max_width must be positive")
        self._max_width = max_width
        return self

    def string_width(self, string_width: Callable[[str], float]) -> Self:
        self._string_width = string_width
        return self

    def new_line(self, new_line: str) -> Self:
        self._new_line = new_line
        return self

    def extra_word_chars(self, extra_word_chars: str | Set[str]) -> Self:
        """Set the characters that count as part of a word, besides letters."""
        self._extra_word_chars = frozenset(extra_word_chars)
        return self

    def include_extra_word_chars(self, include_word_chars: str) -> Self:
        """Add characters that count as part of a word."""
        self._extra_word_chars |= frozenset(include_word_chars)
        return self

    def exclude_extra_word_chars(self, exclude_word_chars: str) -> Self:
        """Remove characters that count as part of a word. Letters always do."""
        self._extra_word_chars -= frozenset(exclude_word_chars)
        return self

    def insert_hyphens(self, insert_hyphens: bool) -> Self:
        self._insert_hyphens = insert_hyphens
        return self

    def break_words(self, break_words: bool) -> Self:
        self._break_words = break_words
        return self

    def wrap(self) -> str:
        out: list[str] = []
        line = word = ""
        broken = False
        previous_was_punctuation = False

        for ch in self._text:
            is_extra = ch in self._extra_word_chars
            if ch == "\n":
                line += word
                if self._too_long(line):
                    line = line.rstrip(WHITESPACE)
                if not _is_whitespace(line):
                    out.append(line)
                out.append(self._new_line)
                line = word = ""
                broken = False
            elif ch == "\r":
                pass
            elif (ch.isalpha() or is_extra) and not previous_was_punctuation:
                word += ch
                if broken and not line:
                    word = _left_trim(word)
                if self._too_long(_right_trim_after_first(line + word)):
                    if line:
                        out += line, self._new_line
                        line = ""
                        word = _left_trim(word)
                    if self._break_words and self._too_long(word):
                        word = self._write_broken_word(out, word)
                    else:
                        broken = True
            else:
                if not _is_whitespace(word):
                    line += word
                    word = ""
                    if broken:
                        line = _left_trim(line)
                word += ch
                if self._too_long(_right_trim_after_first(line + word)):
                    if not line:
                        raise ValueError("line length was zero")
                    if not _is_whitespace(line):
                        out += line, self._new_line
                    line = ""
                    broken = True
            previous_was_punctuation = ch in punctuation and not is_extra

        rest = line + word
        if broken:
            rest = _left_trim(rest)
        if line or not _is_whitespace(rest):
            out.append(rest)
        return "".join(out)

    def _too_long(self, s: str) -> bool:
        return self._string_width(s) > self._max_width

    def _write_broken_word(self, out: list[str], word: str) -> str:
        """Write all but the end of the word, and return that end."""
        if self._insert_hyphens and not _is_whitespace(word[:-2]):
            out += word[:-2], "-", self._new_line
            return word[-2:]
        if not _is_whitespace(word[:-1]):
            out.append(word[:-1])
        out.append(self._new_line)
        return word[-1:]


def from_text(text: str) -> Builder:
    return Builder(text)


def _is_whitespace(s: str) -> bool:
    return not s.strip(WHITESPACE)


def _left_trim(s: str) -> str:
    """Trim leading whitespace, unless there is nothing else."""
    return s.lstrip(WHITESPACE) or s


def _right_trim_after_first(s: str) -> str:
    """Trim trailing whitespace, but always keep the first character."""
    return s[:1] + s[1:].rstrip(WHITESPACE)


class WordWrapTest(unittest.TestCase):
    """The first 19 wrapping tests, then the 6 tests of extra word characters."""

    def check(self, text: str, expected: str) -> None:
        self.assertEqual(from_text(text).max_width(6).wrap(), expected)

    def test_long_line_splits_on_white_space(self) -> None:
        self.check("hello there", "hello\nthere")

    def test_long_line_with_two_spaces_in_middle(self) -> None:
        self.check("hello  there", "hello\nthere")

    def test_long_line_a_lot_of_white_space_in_middle(self) -> None:
        self.check("hello          there", "hello\nthere")

    def test_preceding_whitespace_conserved(self) -> None:
        self.check("  he", "  he")

    def test_preceding_whitespace_long_word(self) -> None:
        self.check("  helloyou", "  hel-\nloyou")

    def test_whitespace_preserved_after_new_line(self) -> None:
        self.check("hello\n  the", "hello\n  the")

    def test_short_line_no_whitespace(self) -> None:
        self.check("hello", "hello")

    def test_short_line_has_whitespace(self) -> None:
        self.check("hi bo", "hi bo")

    def test_empty_text(self) -> None:
        self.check("", "")

    def test_one_letter(self) -> None:
        self.check("a", "a")

    def test_space_then_one_letter(self) -> None:
        self.check(" a", " a")

    def test_new_line_character_preserved(self) -> None:
        self.check("hello\nthere", "hello\nthere")

    def test_carriage_return_removed(self) -> None:
        self.check("hello\r\nthere", "hello\nthere")

    def test_whitespace_conserved_after_new_line(self) -> None:
        self.check("hello\n there", "hello\n there")

    def test_wrap_right_trims_whitespace_before_new_line(self) -> None:
        self.check("abc    \ncde   ", "abc\ncde   ")

    def test_long_word_forces_break(self) -> None:
        self.check("hellothere", "hello-\nthere")

    def test_long_word_forces_break_no_hyphens(self) -> None:
        wrapped = from_text("hellothere").max_width(6).insert_hyphens(False).wrap()
        self.assertEqual(wrapped, "hellot\nhere")

    def test_break_on_comma_does_not_happen_without_space_after(self) -> None:
        self.check("hi,there", "hi,th-\nere")

    def test_no_hyphen_after_digits(self) -> None:
        self.check("1234567890", "123456\n7890")

    def test_set_word_chars(self) -> None:
        wrapped = from_text("abc").max_width(2).extra_word_chars("abc").wrap()
        self.assertEqual(wrapped, "a-\nbc")

    def test_include_word_chars(self) -> None:
        builder = from_text("abc").max_width(2).extra_word_chars("")
        self.assertEqual(builder.include_extra_word_chars("abc").wrap(), "a-\nbc")

    def test_exclude_word_chars(self) -> None:
        builder = from_text("abc").max_width(2).extra_word_chars("abc")
        self.assertEqual(builder.exclude_extra_word_chars("abc").wrap(), "a-\nbc")

    def test_dont_wrap_numbers(self) -> None:
        builder = from_text("hello 123").extra_word_chars("0123456789")
        self.assertEqual(builder.break_words(False).max_width(8).wrap(), "hello\n123")

    def test_numbers_wrap_by_default(self) -> None:
        wrapped = from_text("hello 123").break_words(False).max_width(8).wrap()
        self.assertEqual(wrapped, "hello 12\n3")

    def test_statelessness(self) -> None:
        def builder() -> Builder:
            return from_text("hello super-cool").break_words(False).max_width(12)

        self.assertEqual(builder().wrap(), "hello super-\ncool")
        self.assertEqual(builder().include_extra_word_chars("-").wrap(), "hello\nsuper-cool")
        self.assertEqual(builder().wrap(), "hello super-\ncool")


if __name__ == "__main__":
    unittest.main()

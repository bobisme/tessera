"""Port of DotenvParser.parse from cdimascio/dotenv-java."""

import re
import unittest
from collections.abc import Callable, Sequence
from dataclasses import dataclass
from typing import NamedTuple

# A key and its value, which may be quoted, then an optional comment.
# A quoted value may contain '#'. The comment may contain quotes.
_ENTRY = re.compile(
    r"""
    \s* ([\w.\-]+)
    \s* =
    \s* ( '[^']*' | "[^"]*" | [^\#]* )
    \s* (?: \#.* )?
    """,
    re.ASCII | re.VERBOSE,
)

# The characters that Java's String.trim removes.
_TRIMMED = "".join(map(chr, range(0x21)))


class DotenvException(Exception):
    pass


class DotenvEntry(NamedTuple):
    key: str
    value: str

    def __str__(self) -> str:
        return f"{self.key}={self.value}"


@dataclass(frozen=True)
class DotenvParser:
    """Parses the lines of a .env file.

    `read` returns the lines. It raises DotenvException if the file is missing.
    """

    read: Callable[[], Sequence[str]]
    throw_if_missing: bool = True
    throw_if_malformed: bool = True

    def parse(self) -> list[DotenvEntry]:
        entries = []
        for line in self._lines():
            text = line.strip(_TRIMMED)
            if not text or _is_comment(text):
                continue
            entry = _parse_line(text)
            if entry is not None:
                entries.append(entry)
            elif self.throw_if_malformed:
                raise DotenvException(f"Malformed entry {text}")
        return entries

    def _lines(self) -> Sequence[str]:
        try:
            return self.read()
        except DotenvException:
            if self.throw_if_missing:
                raise
            return []
        except OSError as error:
            raise DotenvException(str(error)) from error


def _is_comment(text: str) -> bool:
    return text.startswith(("#", "////"))


def _parse_line(text: str) -> DotenvEntry | None:
    match = _ENTRY.fullmatch(text)
    return DotenvEntry(match[1], _normalize_value(match[2])) if match else None


def _normalize_value(value: str) -> str:
    """Trim a value and remove the double quotes around it. Single quotes stay."""
    trimmed = value.strip(_TRIMMED)
    if not (trimmed.startswith('"') and trimmed.endswith('"')):
        return trimmed
    # The original measures the untrimmed value, so trailing space moves the end:
    # one space keeps the closing quote, and more is an error. So is a lone quote.
    end = len(value) - 1
    if not 1 <= end <= len(trimmed):
        raise IndexError(f"begin 1, end {end}, length {len(trimmed)}")
    return trimmed[1:end]


_ENV = r"""## Good test EVs
MY_TEST_EV1=my test ev 1
MY_TEST_EV2=my test ev 2
WITHOUT_VALUE=
MULTI_LINE=hello\nworld
TRAILING_COMMENT=value # comment
QUOTED_VALUE="iH4>hb_d0#_GN8d]6" # comment "test"

## Malformed EV!
MY_TEST_EV3
"""

_DOT_ENV = (
    _ENV
    + """
QUOTED_EV1="jdbc:hive2://[domain]:10000/default;principal=hive/_HOST@[REALM]"

## Test ENV that is expected to be overriden by HOME in host env
HOME=dotenv_test_home
"""
)


def _load(content: str | None, *, missing: bool = True, malformed: bool = True) -> dict[str, str]:
    def read() -> list[str]:
        if content is None:
            raise DotenvException("Could not find /missing/.env on the classpath")
        return content.splitlines()

    return dict(DotenvParser(read, missing, malformed).parse())


class BasicTests(unittest.TestCase):
    env_vars = {
        "MY_TEST_EV1": "my test ev 1",
        "MY_TEST_EV2": "my test ev 2",
        "WITHOUT_VALUE": "",
        "MULTI_LINE": "hello\\nworld",
        "TRAILING_COMMENT": "value",
        "QUOTED_VALUE": "iH4>hb_d0#_GN8d]6",
    }

    def test_dotenv_malformed(self) -> None:
        with self.assertRaises(DotenvException):
            _load(_DOT_ENV)

    def test_dotenv_ignore_malformed(self) -> None:
        actual = _load(_DOT_ENV, malformed=False)
        self.assertEqual(actual | self.env_vars, actual)

    def test_dotenv_filename(self) -> None:
        self.assertEqual(_load(_ENV, malformed=False), self.env_vars)

    def test_resource_relative(self) -> None:
        self.assertEqual(_load(_DOT_ENV, malformed=False)["MY_TEST_EV1"], "my test ev 1")

    def test_resource_absolute_dir(self) -> None:
        env = "## Good test EV\nMY_TEST_EV1=Simple Subdirectory\n"
        self.assertEqual(_load(env), {"MY_TEST_EV1": "Simple Subdirectory"})

    def test_resource_absolute_trailing_dot_dir(self) -> None:
        env = "## Good test EV\nMY_TEST_EV1=Trailing Dot Directory With Subdirectory\n"
        self.assertEqual(_load(env), {"MY_TEST_EV1": "Trailing Dot Directory With Subdirectory"})

    def test_dotenv_missing(self) -> None:
        with self.assertRaises(DotenvException):
            _load(None)

    def test_dotenv_ignore_missing(self) -> None:
        self.assertNotIn("MY_TEST_EV1", _load(None, missing=False))


class DotenvTests(unittest.TestCase):
    def test_throw_if_malconfigured(self) -> None:
        with self.assertRaises(DotenvException):
            _load(_DOT_ENV)

    def test_configure_with_ignore_malformed(self) -> None:
        actual = _load(_DOT_ENV, malformed=False)
        for name in ("MY_TEST_EV1", "MY_TEST_EV2", "WITHOUT_VALUE"):
            self.assertEqual(actual[name], BasicTests.env_vars[name])

    def test_configure_with_ignore_missing_and_malformed(self) -> None:
        self.assertEqual(_load(None, missing=False, malformed=False), {})


if __name__ == "__main__":
    unittest.main()

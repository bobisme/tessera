"""Port of EvalEx `Tokenizer.parseNumberLiteral`."""

import re
import unittest
from dataclasses import dataclass
from enum import Enum, auto


class TokenType(Enum):
    NUMBER_LITERAL = auto()


@dataclass(frozen=True)
class Token:
    start_position: int  # counted from 1
    value: str
    type: TokenType


class ParseException(Exception):
    def __init__(self, token: Token, message: str) -> None:
        super().__init__(message)
        self.start_position = token.start_position
        self.end_position = token.start_position + len(token.value) - 1
        self.token_string = token.value


HEX_LITERAL = re.compile(r"0[xX][0-9a-fA-F]*")

# Each character is judged by the one before it, which may lie before the literal.
DECIMAL_LITERAL = re.compile(
    r"""(?: \d
          | (?<! \.   ) \.      # no two dots in a row
          | (?<! [eE] ) [eE]    # no two exponent marks in a row
          | (?<= [eE] ) [+-]    # a sign only directly after the exponent mark
        )*""",
    re.VERBOSE,
)


def parse_number_literal(text: str, index: int) -> Token:
    """Read the number literal that starts at `text[index]`.

    The caller has checked that a digit, or a dot and a digit, is there.
    """
    if match := HEX_LITERAL.match(text, index):
        return Token(index + 1, match[0], TokenType.NUMBER_LITERAL)

    match = DECIMAL_LITERAL.match(text, index)
    token = Token(index + 1, match[0], TokenType.NUMBER_LITERAL)
    if re.search(r"[eE]", token.value) and token.value.endswith(("e", "E", "+", "-", ".")):
        raise ParseException(token, "Illegal scientific format")
    return token


class TokenizerNumberLiteralTest(unittest.TestCase):
    def assert_parsed(self, text: str, start_position: int, value: str) -> None:
        index = len(text) - len(text.lstrip())
        token = parse_number_literal(text, index)
        self.assertEqual(token, Token(start_position, value, TokenType.NUMBER_LITERAL))
        self.assertEqual(text[index + len(token.value) :].strip(), "")

    def test_single_digit(self) -> None:
        self.assert_parsed("7", 1, "7")

    def test_multiple_digit(self) -> None:
        self.assert_parsed("888", 1, "888")

    def test_blanks(self) -> None:
        self.assert_parsed("\t 123 \r\n", 3, "123")

    def test_decimal(self) -> None:
        self.assert_parsed("123.834", 1, "123.834")

    def test_decimal_start(self) -> None:
        self.assert_parsed(".9", 1, ".9")

    def test_decimal_end(self) -> None:
        self.assert_parsed("123.", 1, "123.")

    def test_hex_number_simple(self) -> None:
        self.assert_parsed("0x0", 1, "0x0")

    def test_hex_number_long(self) -> None:
        self.assert_parsed("0x3ABCDEF0", 1, "0x3ABCDEF0")
        self.assert_parsed(" \t0x3abcdefAbcdef09873EE ", 3, "0x3abcdefAbcdef09873EE")

    def test_hex_number_blank(self) -> None:
        self.assert_parsed(" \t0x3abcdefAbcdef09873EE ", 3, "0x3abcdefAbcdef09873EE")

    def test_sci_ok(self) -> None:
        for text in ("2e1", "2E1", "2e-1", "2E-1", "2e+1", "2E+1"):
            with self.subTest(text):
                self.assert_parsed(text, 1, text)

    def test_scientific_literals_parse_exception(self) -> None:
        for text in ("2e", "2E", "2e+", "2E+", "2e-", "2E-", "2e.", "2E.", "2ex", "2Ex"):
            with self.subTest(text):
                with self.assertRaisesRegex(ParseException, "^Illegal scientific format$"):
                    parse_number_literal(text, 0)


if __name__ == "__main__":
    unittest.main()

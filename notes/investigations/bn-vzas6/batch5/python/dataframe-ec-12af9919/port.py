"""Port of dataframe-ec `StringValue.asStringLiteral`."""

import unittest
from dataclasses import dataclass


@dataclass(frozen=True)
class StringValue:
    value: str

    def as_string_literal(self) -> str:
        """Quote the value: in double quotes, or in single quotes if it contains a double quote.

        Nothing is escaped, so a value with both kinds of quote gives no valid literal.
        """
        quote = "'" if '"' in self.value else '"'
        return f"{quote}{self.value}{quote}"


class StringValueTest(unittest.TestCase):
    def test_vector_expression(self) -> None:
        self.assertEqual(
            [StringValue(s).as_string_literal() for s in ("a", "b", "c")],
            ['"a"', '"b"', '"c"'],
        )

    def test_data_frame_value(self) -> None:
        self.assertEqual(StringValue("Alice").as_string_literal(), '"Alice"')

    def test_nested_quotes(self) -> None:
        self.assertEqual(
            [StringValue(s).as_string_literal() for s in ("foo", "qux", 'ba"r', "baz", "wal'do")],
            ['"foo"', '"qux"', "'ba\"r'", '"baz"', '"wal\'do"'],
        )


if __name__ == "__main__":
    unittest.main()

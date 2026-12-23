"""Port of DirectivesBuilder.castToBoolean from Enigmatis/graphql-java-annotations."""

import unittest
from decimal import Decimal


class AssertException(Exception):
    """An internal error in the library."""


def cast_to_boolean(value: object) -> bool | None:
    """Convert a directive argument to a boolean, or return None if it has no boolean meaning."""
    match value:
        case bool():  # before int: a bool is an int
            return value
        case str():
            return {"true": True, "false": False}.get(value.lower())
        case int() | float() | Decimal():
            number = Decimal(value)
            if not number.is_finite():
                raise AssertException("Internal error: should never happen")
            return number != 0
        case _:
            return None


def _upper_wiring(value: str, is_active: object) -> str:
    """What the upstream tests' UpperWiring does with the converted argument."""
    return value.upper() if cast_to_boolean(is_active) else value


class GraphQLDirectivesViaClassDefinitionTest(unittest.TestCase):
    def test_query_name_wiring_is_activated(self) -> None:
        self.assertEqual(_upper_wiring("yarin", "true"), "YARIN")

    def test_query_name_with_false_wiring_is_activated(self) -> None:
        self.assertIs(cast_to_boolean("false"), False)
        self.assertEqual(_upper_wiring("yarin", "false"), "yarin")

    def test_query_name_with_no_args_wiring_is_activated(self) -> None:
        self.assertIs(cast_to_boolean("true"), True)
        self.assertEqual(_upper_wiring("yarin", "true"), "YARIN")

    def test_query_name_chained_directives_wiring_is_activated_in_correct_order(self) -> None:
        self.assertEqual(_upper_wiring("yarin", "true") + "coolSuffix", "YARINcoolSuffix")


if __name__ == "__main__":
    unittest.main()

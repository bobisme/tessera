"""Port of DslParamsParser.SimpleArgumentProcessor.addValue from LMAX-Exchange/Simple-DSL."""

import re
import unittest
from collections.abc import Sequence
from dataclasses import dataclass

# The characters that Java's String.trim removes.
_TRIMMED = "".join(map(chr, range(0x21)))


@dataclass(frozen=True)
class DslArg:
    """The part of a DSL argument's specification that decides which values it takes.

    An argument allows multiple values if it has a separator for them.
    """

    name: str
    multiple_value_separator: str | None = None
    allowed_values: Sequence[str] | None = None


def add_value(arg: DslArg, value: str, values: list[str]) -> None:
    """Check a value, or each of several separated values, and append it to `values`."""
    if arg.multiple_value_separator is None:
        _add_single_value(arg, value, values)
        return
    for single_value in _split(value, arg.multiple_value_separator):
        _add_single_value(arg, single_value.strip(_TRIMMED), values)


def _add_single_value(arg: DslArg, value: str, values: list[str]) -> None:
    _check_can_add_value(arg, values)
    values.append(_check_valid_value(arg, value))


def _check_can_add_value(arg: DslArg, values: Sequence[str]) -> None:
    if arg.multiple_value_separator is None and len(values) == 1:
        raise ValueError(f"Multiple {arg.name} parameters are not allowed")


def _check_valid_value(arg: DslArg, value: str) -> str:
    """Return the allowed value that equals this one apart from case."""
    if arg.allowed_values is None:
        return value
    for allowed_value in arg.allowed_values:
        if allowed_value.casefold() == value.casefold():
            return allowed_value
    allowed = ", ".join(arg.allowed_values)
    raise ValueError(f"{arg.name} parameter value '{value}' must be one of: [{allowed}]")


def _split(value: str, separator: str) -> list[str]:
    """Split as Java does: drop trailing empty parts, and split at every character if
    the separator is empty. A value without the separator is one part, even if empty."""
    if not value or separator not in value:
        return [value]
    parts = value.split(separator) if separator else list(value)
    while parts and not parts[-1]:
        parts.pop()
    return parts


def _parse(args: Sequence[str], *parameters: DslArg) -> dict[str, list[str]]:
    """Give each named argument to add_value, as the parser does. Groups are not modelled."""
    by_name = {parameter.name.lower(): parameter for parameter in parameters}
    values: dict[str, list[str]] = {name: [] for name in by_name}
    for arg in args:
        name, value = (part.strip() for part in re.split("[=:]", arg, maxsplit=1))
        add_value(by_name[name.lower()], value, values[name.lower()])
    return values


class DslParamsParserTest(unittest.TestCase):
    def assert_error(self, message: str, args: Sequence[str], *parameters: DslArg) -> None:
        with self.assertRaises(ValueError) as caught:
            _parse(args, *parameters)
        self.assertEqual(str(caught.exception), message)

    def test_extract_required_args_when_named(self) -> None:
        params = _parse(["a=1", "b=2"], DslArg("a"), DslArg("b"))
        self.assertEqual(params, {"a": ["1"], "b": ["2"]})

    def test_multiple_required_args_when_all_params_are_named(self) -> None:
        params = _parse(["a=1", "b=2", "b=3", "c=4"], DslArg("a"), DslArg("b", ","), DslArg("c"))
        self.assertEqual(params, {"a": ["1"], "b": ["2", "3"], "c": ["4"]})

    def test_multiple_values_using_the_default_separator(self) -> None:
        params = _parse(["a=1", "b=2, 3", "c=4"], DslArg("a"), DslArg("b", ","), DslArg("c"))
        self.assertEqual(params, {"a": ["1"], "b": ["2", "3"], "c": ["4"]})

    def test_multiple_values_using_a_custom_separator(self) -> None:
        params = _parse(["a=1", "b=2,00;3,00", "c=4"], DslArg("a"), DslArg("b", ";"), DslArg("c"))
        self.assertEqual(params, {"a": ["1"], "b": ["2,00", "3,00"], "c": ["4"]})

    def test_multiple_values_using_a_custom_separator_and_ignore_regex(self) -> None:
        params = _parse(
            ["a=1", "b=2,00.3,00", "c=4[a-z]5"], DslArg("a"), DslArg("b", "."), DslArg("c", "[a-z]")
        )
        self.assertEqual(params, {"a": ["1"], "b": ["2,00", "3,00"], "c": ["4", "5"]})

    def test_multiple_args_with_optional_args_in_random_order(self) -> None:
        params = _parse(
            ["a=1", "b=2", "b=3", "c=4", "d=5", "c=6"],
            DslArg("a"),
            DslArg("b", ","),
            DslArg("c", ","),
            DslArg("d"),
        )
        self.assertEqual(params, {"a": ["1"], "b": ["2", "3"], "c": ["4", "6"], "d": ["5"]})

    def test_detect_presence_of_params_with_multiple_values_allowed(self) -> None:
        self.assertTrue(_parse(["a=1", "a=2"], DslArg("a", ","))["a"])

    def test_match_params_ignoring_case(self) -> None:
        params = _parse(["a=1", "B=2"], DslArg("A"), DslArg("b"))
        self.assertEqual(params, {"a": ["1"], "b": ["2"]})

    def test_multiple_values_for_param_in_group(self) -> None:
        params = _parse(["value: 1", "value: 2"], DslArg("value", ","))
        self.assertEqual(params, {"value": ["1", "2"]})

    def test_multiple_values_for_param_in_group_using_the_default_separator(self) -> None:
        self.assertEqual(_parse(["value: 1, 2"], DslArg("value", ",")), {"value": ["1", "2"]})

    def test_multiple_values_for_param_in_group_using_a_custom_separator(self) -> None:
        self.assertEqual(_parse(["value: 1;2"], DslArg("value", ";")), {"value": ["1", "2"]})

    def test_allowed_values_ignore_case_and_return_the_case_in_the_dsl(self) -> None:
        params = _parse(["myValue: abc", "myValue: DeF"], DslArg("myValue", ",", ["abc", "def"]))
        self.assertEqual(params, {"myvalue": ["abc", "def"]})

    def test_allowed_values_ignore_case_within_repeating_groups(self) -> None:
        params = _parse(
            ["a: value", "myGroup: joe", "myValue: a"],
            DslArg("a"),
            DslArg("myGroup", allowed_values=["Joe", "Jenny"]),
            DslArg("myValue", allowed_values=["A", "B"]),
        )
        self.assertEqual(params, {"a": ["value"], "mygroup": ["Joe"], "myvalue": ["A"]})

    def test_allowed_values_specified_via_a_boolean(self) -> None:
        params = _parse(["thisWorks: true"], DslArg("thisWorks", allowed_values=["true", "false"]))
        self.assertEqual(params, {"thisworks": ["true"]})

    def test_error_if_value_does_not_match_boolean(self) -> None:
        self.assert_error(
            "thisWorks parameter value 'NO' must be one of: [true, false]",
            ["thisWorks: NO"],
            DslArg("thisWorks", allowed_values=["true", "false"]),
        )

    def test_allowed_values_specified_via_an_enum(self) -> None:
        params = _parse(
            ["pet: DRAGON"], DslArg("pet", allowed_values=["COW", "SHEEP", "GOAT", "DRAGON"])
        )
        self.assertEqual(params, {"pet": ["DRAGON"]})

    def test_error_if_value_does_not_match_enum(self) -> None:
        self.assert_error(
            "pet parameter value 'UNICORN' must be one of: [COW, SHEEP, GOAT, DRAGON]",
            ["pet: UNICORN"],
            DslArg("pet", allowed_values=["COW", "SHEEP", "GOAT", "DRAGON"]),
        )

    def test_error_if_two_values_provided_when_multiple_are_not_allowed(self) -> None:
        self.assert_error(
            "Multiple foo parameters are not allowed", ["foo: value1", "foo: value2"], DslArg("foo")
        )

    def test_error_if_invalid_value(self) -> None:
        self.assert_error(
            "myValue parameter value '1' must be one of: [A, B]",
            ["a: value", "myValue: 1"],
            DslArg("a"),
            DslArg("myValue", allowed_values=["A", "B"]),
        )

    def test_error_if_invalid_value_in_repeating_group(self) -> None:
        self.assert_error(
            "myValue parameter value '1' must be one of: [A, B]",
            ["a: value", "myGroup: Joe", "myValue: 1"],
            DslArg("a"),
            DslArg("myGroup"),
            DslArg("myValue", allowed_values=["A", "B"]),
        )

    def test_error_if_invalid_value_in_repeating_group_identity(self) -> None:
        self.assert_error(
            "myGroup parameter value 'Joe' must be one of: [A, B]",
            ["a: value", "myGroup: Joe", "myValue: 1"],
            DslArg("a"),
            DslArg("myGroup", allowed_values=["A", "B"]),
            DslArg("myValue"),
        )


if __name__ == "__main__":
    unittest.main()

"""Port of urnlib `RQF_RFC8141.initialToString` (its `toString`)."""

import unittest
from collections.abc import Mapping
from dataclasses import dataclass
from types import MappingProxyType
from typing import ClassVar


@dataclass(frozen=True)
class RQF_RFC8141:
    """The optional resolution, query and fragment components of a URN (RFC 8141, 2.3)."""

    resolution_parameters: Mapping[str, str]
    query_parameters: Mapping[str, str]
    fragment: str

    NULL: ClassVar[RQF_RFC8141]

    def __post_init__(self) -> None:
        # The messages name the wrong parameters in the original too.
        if self.query_parameters is None:
            raise ValueError("Resolution parameter map cannot be null")
        if self.fragment is None:
            raise ValueError("Query parameter map cannot be null")
        if self.resolution_parameters is None:
            raise ValueError("Fragment string cannot be null")
        for name in ("resolution_parameters", "query_parameters"):
            read_only = MappingProxyType(dict(getattr(self, name)))
            object.__setattr__(self, name, read_only)

    def __hash__(self) -> int:
        return hash(
            (
                frozenset(self.resolution_parameters.items()),
                frozenset(self.query_parameters.items()),
                self.fragment,
            )
        )

    def __str__(self) -> str:
        text = ""
        if self.resolution_parameters:
            text += "?+" + join_parameters(self.resolution_parameters)
        if self.query_parameters:
            text += "?=" + join_parameters(self.query_parameters)
        if self.fragment:
            text += "#" + self.fragment
        return text


RQF_RFC8141.NULL = RQF_RFC8141({}, {}, "")


def join_parameters(parameters: Mapping[str, str]) -> str:
    return "&".join(f"{key}={value}" for key, value in parameters.items())


class RQFRFC8141Test(unittest.TestCase):
    def test_null_object_is_empty(self) -> None:
        null = RQF_RFC8141.NULL
        self.assertFalse(null.resolution_parameters)
        self.assertFalse(null.query_parameters)
        self.assertFalse(null.fragment)

    def test_null_object_is_equal_to_itself(self) -> None:
        self.assertEqual(RQF_RFC8141.NULL, RQF_RFC8141.NULL)

    def test_null_objects_have_equal_hash_codes(self) -> None:
        self.assertEqual(hash(RQF_RFC8141.NULL), hash(RQF_RFC8141.NULL))

    def test_null_object_is_not_equal_to_null(self) -> None:
        self.assertNotEqual(RQF_RFC8141.NULL, None)

    def test_passing_null_as_resolution_parameter_map_throws_exception(self) -> None:
        with self.assertRaises(ValueError):
            RQF_RFC8141(None, {}, "")

    def test_passing_null_as_query_parameter_map_throws_exception(self) -> None:
        with self.assertRaises(ValueError):
            RQF_RFC8141({}, None, "")

    def test_passing_null_as_fragment_throws_exception(self) -> None:
        with self.assertRaises(ValueError):
            RQF_RFC8141({}, {}, None)

    def test_to_string_with_parameters_and_fragment(self) -> None:
        urn = RQF_RFC8141(
            # In the order in which Java's HashMap happens to list them.
            {"resolutionParameter1": "foo1", "resolutionParameter0": "foo0"},
            {"queryParameter0": "bar0", "queryParameters1": "bar1"},
            "fragment0",
        )
        self.assertEqual(
            str(urn),
            "?+resolutionParameter1=foo1&resolutionParameter0=foo0"
            "?=queryParameter0=bar0&queryParameters1=bar1#fragment0",
        )

    def test_to_string_without_parameter_and_fragment(self) -> None:
        self.assertEqual(str(RQF_RFC8141({}, {}, "")), "")


if __name__ == "__main__":
    unittest.main()

"""Port of ConfigMe's PropertyListBuilder (add and create)."""

import unittest
from collections.abc import Iterator
from dataclasses import dataclass
from typing import Any


class ConfigMeException(Exception):
    pass


@dataclass(frozen=True, eq=False)
class Property[T]:
    path: str
    default_value: T


class PropertyListBuilder:
    """Builds a list of properties, grouped by path and ordered by insertion."""

    def __init__(self) -> None:
        self._root_entries: dict[str, object] = {}

    def add(self, prop: Property[Any]) -> None:
        *parents, last = prop.path.split(".")
        entries = self._root_entries
        for name in parents:
            entries = _get_child_map(entries, name)
            if not name:
                raise _malformed_path(prop.path)

        if last in entries:
            raise ConfigMeException(f"Path at '{prop.path}' already exists")
        if parents and not last:
            raise _malformed_path(prop.path)
        entries[last] = prop

    def create(self) -> list[Property[Any]]:
        result = list(_collect_entries(self._root_entries))
        if len(result) > 1 and "" in self._root_entries:
            raise ConfigMeException(
                'A property at the root path ("") cannot be defined alongside '
                "other properties as the paths would conflict"
            )
        return result


def _malformed_path(path: str) -> ConfigMeException:
    return ConfigMeException(
        f"The path at '{path}' is malformed: dots may not be at the beginning or end "
        "of a path, and dots may not appear multiple times successively."
    )


def _get_child_map(parent: dict[str, object], name: str) -> dict[str, object]:
    match parent.setdefault(name, {}):
        case dict() as child:
            return child
        case Property():
            raise ConfigMeException(f"Unexpected entry found at path '{name}'")
        case other:
            raise ConfigMeException(f"Value of unknown type found at '{name}': {other}")


def _collect_entries(entries: dict[str, object]) -> Iterator[Property[Any]]:
    for entry in entries.values():
        match entry:
            case dict():
                yield from _collect_entries(entry)
            case Property():
                yield entry


def _property(path: str) -> Property[str]:
    return Property(path, "")


class PropertyListBuilderTest(unittest.TestCase):
    def setUp(self) -> None:
        self.properties = PropertyListBuilder()

    def assert_add_fails(self, path: str, message: str) -> None:
        with self.assertRaises(ConfigMeException) as caught:
            self.properties.add(_property(path))
        self.assertEqual(str(caught.exception), message)

    def test_should_keep_entries_by_insertion_and_group(self) -> None:
        for path in (
            "japan.toyota", "indonesia.jakarta.koja", "japan.tokyo.sumida",
            "china.shanghai", "egypt.cairo", "china.shenzhen", "china.tianjin",
            "indonesia.jakarta.tugu", "egypt.luxor", "japan.nagoya", "japan.tokyo.taito",
        ):
            self.properties.add(_property(path))
        self.assertEqual(
            [prop.path for prop in self.properties.create()],
            [
                "japan.toyota", "japan.tokyo.sumida", "japan.tokyo.taito", "japan.nagoya",
                "indonesia.jakarta.koja", "indonesia.jakarta.tugu", "china.shanghai",
                "china.shenzhen", "china.tianjin", "egypt.cairo", "egypt.luxor",
            ],
        )

    def test_should_throw_for_same_property_added(self) -> None:
        self.properties.add(_property("test.version"))
        self.properties.add(_property("test.name"))
        self.assert_add_fails("test.version", "Path at 'test.version' already exists")
        self.assertEqual(len(self.properties.create()), 2)

    def test_should_throw_for_property_having_illegal_child(self) -> None:
        self.properties.add(_property("test.version"))
        self.assert_add_fails("test.version.major", "Unexpected entry found at path 'version'")
        self.assertEqual(len(self.properties.create()), 1)

    def test_should_throw_for_unknown_internal_entry(self) -> None:
        self.properties.add(_property("test.name"))
        unknown = object()
        test_entries = self.properties._root_entries["test"]
        assert isinstance(test_entries, dict)
        test_entries["version"] = unknown
        self.assert_add_fails(
            "test.version.minor", f"Value of unknown type found at 'version': {unknown}"
        )
        self.assertEqual(len(self.properties.create()), 1)

    def test_should_support_root_property(self) -> None:
        root_property = _property("")
        self.properties.add(root_property)
        self.assertEqual(self.properties.create(), [root_property])

    def test_should_throw_for_root_path_and_other_property(self) -> None:
        self.properties.add(_property(""))
        self.properties.add(_property("enabled"))
        with self.assertRaises(ConfigMeException) as caught:
            self.properties.create()
        self.assertEqual(
            str(caught.exception),
            'A property at the root path ("") cannot be defined alongside other '
            "properties as the paths would conflict",
        )

    def test_should_throw_for_malformed_property_path(self) -> None:
        for path in (".", "..", ".security", "security.", "alf..beta", "security.hash..version.minor"):
            with self.subTest(path=path):
                self.properties = PropertyListBuilder()
                self.assert_add_fails(
                    path,
                    f"The path at '{path}' is malformed: dots may not be at the beginning or end "
                    "of a path, and dots may not appear multiple times successively.",
                )


if __name__ == "__main__":
    unittest.main()

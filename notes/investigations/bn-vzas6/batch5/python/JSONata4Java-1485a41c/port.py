"""Port of OrderByOperator.orderBy from IBM/JSONata4Java."""

import math
import unittest
from collections.abc import Sequence
from enum import Enum
from functools import cmp_to_key
from typing import Any, NamedTuple

type Json = None | bool | int | float | str | list[Json] | dict[str, Json]


class OrderByOrder(Enum):
    ASC = "asc"
    DESC = "desc"


class OrderByField(NamedTuple):
    name: str
    order: OrderByOrder = OrderByOrder.ASC


def order_by(elements: Sequence[Json], sort_fields: Sequence[OrderByField]) -> list[Json]:
    """Return the elements sorted by the given fields, most significant first.

    A field orders two elements only if both have it and its values are both text,
    both numbers or both booleans. Otherwise the next field decides. The sort is stable.
    """

    def compare(left: Json, right: Json) -> int:
        for name, order in sort_fields:
            left_key, right_key = _sort_key(left, name), _sort_key(right, name)
            if left_key is None or right_key is None or left_key[0] != right_key[0]:
                continue
            if left_key != right_key:
                ascending = -1 if left_key < right_key else 1
                return -ascending if order is OrderByOrder.DESC else ascending
        return 0

    return sorted(elements, key=cmp_to_key(compare))


def _sort_key(element: Json, name: str) -> tuple[Any, ...] | None:
    """The kind of the field's value and a key that orders values of that kind."""
    if not isinstance(element, dict):
        return None
    match element.get(name):
        case bool(value):  # before int: a bool is an int
            return "boolean", value
        case int(value) | float(value):
            number = _to_double(value)
            return "number", number, math.copysign(1.0, number)  # -0.0 is below 0.0
        case str(value):
            # Java orders text by UTF-16 code unit, not by code point.
            return "text", value.encode("utf-16-be", "surrogatepass")
        case _:
            return None


def _to_double(value: int | float) -> float:
    """Convert as Java does: an integer too large for a double becomes infinite."""
    try:
        return float(value)
    except OverflowError:
        return math.inf if value > 0 else -math.inf


def _row(id: Json, content: Json) -> Json:
    return {"id": id, "content": content}


class OpOrderByTest(unittest.TestCase):
    def test_ordered(self) -> None:
        rows = [_row("2", "2"), _row("2", "1"), _row("1", "1")]
        self.assertEqual(
            order_by(rows, [OrderByField("id"), OrderByField("content")]),
            [_row("1", "1"), _row("2", "1"), _row("2", "2")],
        )

    def test_ordered_ascending(self) -> None:
        rows = [_row("2", "2"), _row("2", "1"), _row("1", "1")]
        asc = OrderByOrder.ASC
        self.assertEqual(
            order_by(rows, [OrderByField("id", asc), OrderByField("content", asc)]),
            [_row("1", "1"), _row("2", "1"), _row("2", "2")],
        )

    def test_ordered_descending(self) -> None:
        rows = [_row("2", "1"), _row("2", "2"), _row("1", "1")]
        desc = OrderByOrder.DESC
        self.assertEqual(
            order_by(rows, [OrderByField("id", desc), OrderByField("content", desc)]),
            [_row("2", "2"), _row("2", "1"), _row("1", "1")],
        )

    def test_ordered_mixed(self) -> None:
        rows = [_row("1", "1"), _row("2", "1"), _row("2", "2")]
        self.assertEqual(
            order_by(rows, [OrderByField("id", OrderByOrder.DESC), OrderByField("content")]),
            [_row("2", "1"), _row("2", "2"), _row("1", "1")],
        )

    def test_ordered_numeric(self) -> None:
        rows = [_row(2, "2"), _row(2, "1"), _row(1, "1")]
        self.assertEqual(
            order_by(rows, [OrderByField("id"), OrderByField("content")]),
            [_row(1, "1"), _row(2, "1"), _row(2, "2")],
        )


if __name__ == "__main__":
    unittest.main()

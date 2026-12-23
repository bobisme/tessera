"""Port of OnlineStockSpan.calculateSpans from nikoo28/java-solutions."""

import unittest
from collections.abc import Sequence


def calculate_spans(prices: Sequence[int]) -> list[int]:
    """For each day, count the days back to the last price that was at least as high.

    If no earlier price was, the span covers every day so far.
    """
    if not prices:
        raise IndexError("prices is empty")

    spans: list[int] = []
    index_stack: list[int] = []  # days whose price no later day has exceeded
    for day, price in enumerate(prices):
        while index_stack and prices[index_stack[-1]] < price:
            index_stack.pop()
        spans.append(day - index_stack[-1] if index_stack else day + 1)
        index_stack.append(day)
    return spans


class OnlineStockSpanTest(unittest.TestCase):
    def test_calculate_spans_1(self) -> None:
        self.assertEqual(calculate_spans([100, 80, 60, 70, 60, 75, 85]), [1, 1, 1, 2, 1, 4, 6])

    def test_calculate_spans_2(self) -> None:
        self.assertEqual(calculate_spans([100, 60, 70, 65, 80, 85, 200]), [1, 1, 2, 1, 4, 5, 7])

    def test_calculate_spans_3(self) -> None:
        self.assertEqual(calculate_spans([100]), [1])

    def test_calculate_spans_4(self) -> None:
        self.assertEqual(calculate_spans([100, 90, 80, 70, 60, 50, 40]), [1] * 7)

    def test_calculate_spans_5(self) -> None:
        self.assertEqual(
            calculate_spans([100, 110, 120, 130, 140, 150, 160]), [1, 2, 3, 4, 5, 6, 7]
        )

    def test_calculate_spans_6(self) -> None:
        self.assertEqual(calculate_spans([10, 10, 10, 10]), [1, 1, 1, 1])


if __name__ == "__main__":
    unittest.main()

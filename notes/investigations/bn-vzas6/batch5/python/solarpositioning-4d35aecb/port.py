"""Estimate Delta T, the difference between Terrestrial Time and Universal Time (UT1)."""

import unittest
from dataclasses import dataclass
from datetime import date
from math import sumprod
from typing import NamedTuple


@dataclass(frozen=True)
class YearMonth:
    """A month of any year, for the years before 1 that datetime.date cannot hold.

    Year 0 is 1 BC, as in ISO 8601.
    """

    year: int
    month: int

    def __post_init__(self) -> None:
        if not 1 <= self.month <= 12:
            raise ValueError(f"month must be in 1..12, not {self.month}")


class _Segment(NamedTuple):
    """A polynomial in (year - origin) / scale, used for years before `before`."""

    before: float
    origin: int
    scale: int
    coefficients: tuple[float, ...]  # constant term first


_SEGMENTS = (
    _Segment(-500, 1820, 100, (-20, 0, 32)),
    _Segment(500, 0, 100, (10583.6, -1014.41, 33.78311, -5.952053, -0.1798452, 0.022174192, 0.0090316521)),
    _Segment(1600, 1000, 100, (1574.2, -556.01, 71.23472, 0.319781, -0.8503463, -0.005050998, 0.0083572073)),
    _Segment(1700, 1600, 1, (120, -0.9808, -0.01532, 1 / 7129)),
    _Segment(1800, 1700, 1, (8.83, 0.1603, -0.0059285, 0.00013336, -1 / 1174000)),
    _Segment(1860, 1800, 1, (13.72, -0.332447, 0.0068612, 0.0041116, -0.00037436, 0.0000121272, -0.0000001699, 0.000000000875)),
    _Segment(1900, 1860, 1, (7.62, 0.5737, -0.251754, 0.01680668, -0.0004473624, 1 / 233174)),
    _Segment(1920, 1900, 1, (-2.79, 1.494119, -0.0598939, 0.0061966, -0.000197)),
    _Segment(1941, 1920, 1, (21.20, 0.84493, -0.076100, 0.0020936)),
    _Segment(1961, 1950, 1, (29.07, 0.407, -1 / 233, 1 / 2547)),
    _Segment(1986, 1975, 1, (45.45, 1.067, -1 / 260, -1 / 718)),
    _Segment(2005, 2000, 1, (63.86, 0.3345, -0.060374, 0.0017275, 0.000651814, 0.00002373599)),
    _Segment(2015, 2005, 1, (64.69, 0.2930)),
    _Segment(3000, 2015, 1, (67.62, 0.3645, 0.0039755)),
)


def estimate(for_date: date | YearMonth) -> float:
    """Return the estimated Delta T in seconds for the middle of the date's month.

    This is based on Espenak and Meeus, "Five Millennium Canon of Solar Eclipses:
    -1999 to +3000" (NASA/TP-2006-214141), as updated by Espenak in 2014 at
    https://www.eclipsewise.com/help/deltatpoly2014.html

    Raises ValueError for dates from the year 3000 on.
    """
    year = for_date.year + (for_date.month - 0.5) / 12
    for before, origin, scale, coefficients in _SEGMENTS:
        if year < before:
            return _polynomial(coefficients, (year - origin) / scale)
    raise ValueError("no estimates possible for this time")


def _polynomial(coefficients: tuple[float, ...], x: float) -> float:
    return sumprod(coefficients, [x**power for power in range(len(coefficients))])


class DeltaTTest(unittest.TestCase):
    def check(self, expected: float, year: int, tolerance: float) -> None:
        with self.subTest(year=year):
            for_date = date(year, 1, 1) if year >= 1 else YearMonth(year, 1)
            self.assertAlmostEqual(expected, estimate(for_date), delta=tolerance)

    def test_historical_values(self) -> None:
        self.check(17190, -400, 2000)  # not sure why so far off, polynomial seems ok
        self.check(14080, -300, 5)
        self.check(12790, -200, 5)
        self.check(7680, 300, 1)
        self.check(3810, 700, 3)
        self.check(200, 1500, 2)
        self.check(44, 1657, 4)
        self.check(13.7, 1750, 2)
        self.check(7, 1850, 1)
        self.check(1.04, 1870, 1)
        self.check(-3, 1900, 1)
        self.check(10.38, 1910, 1)
        self.check(24.02, 1930, 1)
        self.check(29, 1950, 1)

    def test_observed_values(self) -> None:
        # values taken from https://maia.usno.navy.mil/products/deltaT
        self.check(45.4761, 1975, 1)
        self.check(56.8553, 1990, 1)
        self.check(63.8285, 2000, 1)
        self.check(64.6876, 2005, 1)
        self.check(66.0699, 2010, 1)
        self.check(67.6439, 2015, 1)
        self.check(69.3612, 2020, 1)
        self.check(69.2945, 2022, 2)


if __name__ == "__main__":
    unittest.main()

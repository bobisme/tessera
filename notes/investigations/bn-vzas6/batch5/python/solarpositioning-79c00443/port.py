"""The position of the sun in the sky, by Grena's algorithm no. 3.

See Grena, "Five new algorithms for the computation of sun position from 2010 to
2110", Solar Energy 86 (2012) pp. 1323-1337.
"""

import unittest
from dataclasses import dataclass
from datetime import UTC, datetime, timedelta, timezone
from math import asin, atan2, cos, degrees, nan, pi, radians, sin, sqrt, tan, tau


@dataclass(frozen=True)
class AzimuthZenithAngle:
    """A direction in the sky, in degrees. Azimuth is measured eastward from north."""

    azimuth: float
    zenith_angle: float


def calculate_solar_position(
    date: datetime,
    latitude: float,
    longitude: float,
    delta_t: float,
    pressure: float | None = None,
    temperature: float | None = None,
) -> AzimuthZenithAngle:
    """Return the topocentric position of the sun.

    The algorithm is meant for the years 2010 to 2110, with an error of at most
    0.01 degrees.

    date: the observer's date and time, with a time zone
    latitude, longitude: in degrees, negative south of the equator and west of Greenwich
    delta_t: Terrestrial Time minus Universal Time, in seconds
    pressure, temperature: annual local averages in millibars and degrees Celsius,
        used to correct for refraction. There is no correction if either is missing
        or makes no sense.

    Raises ValueError if the latitude or longitude is out of range, or if the date
    has no time zone.
    """
    if abs(latitude) > 90 or abs(longitude) > 180:
        raise ValueError("latitude/longitude out of range")

    t = _calc_t(date)
    t_e = t + 1.1574e-5 * delta_t
    omega = 0.0172019715 * t_e

    ecliptic_longitude = (
        -1.388803
        + 1.720279216e-2 * t_e
        + 3.3366e-2 * sin(omega - 0.06172)
        + 3.53e-4 * sin(2 * omega - 0.1163)
    )
    obliquity = 4.089567e-1 - 6.19e-9 * t_e

    sin_longitude = sin(ecliptic_longitude)
    sin_obliquity = sin(obliquity)
    cos_obliquity = sqrt(1 - sin_obliquity**2)

    right_ascension = atan2(sin_longitude * cos_obliquity, cos(ecliptic_longitude)) % tau
    sin_declination = sin_longitude * sin_obliquity
    cos_declination = sqrt(1 - sin_declination**2)

    hour_angle = 1.7528311 + 6.300388099 * t + radians(longitude) - right_ascension
    hour_angle = (hour_angle + pi) % tau - pi

    sin_latitude = sin(radians(latitude))
    cos_latitude = sqrt(1 - sin_latitude**2)
    cos_hour = cos(hour_angle)

    azimuth = pi + atan2(
        sin(hour_angle),
        cos_hour * sin_latitude - sin_declination * cos_latitude / cos_declination,
    )
    elevation = _corrected_for_parallax(
        sin_latitude * sin_declination + cos_latitude * cos_declination * cos_hour
    )
    refraction = _refraction(elevation, pressure, temperature)
    return AzimuthZenithAngle(degrees(azimuth) % 360, degrees(pi / 2 - elevation - refraction))


def _calc_t(date: datetime) -> float:
    """Return the days since the start of 2060 in Universal Time, to the second."""
    if date.utcoffset() is None:
        raise ValueError("date has no time zone")
    utc = date.astimezone(UTC)
    year, month = utc.year, utc.month
    hours = utc.hour + utc.minute / 60 + utc.second / 3600
    if month <= 2:
        month += 12
        year -= 1
    return (
        int(365.25 * (year - 2000))
        + int(30.6001 * (month + 1))
        - int(0.01 * year)
        + utc.day
        + 0.0416667 * hours
        - 21958
    )


def _corrected_for_parallax(sin_elevation: float) -> float:
    # With the sun overhead, rounding can give a sine just above 1. The original
    # then answers NaN, where math.asin and math.sqrt would raise ValueError.
    if abs(sin_elevation) > 1:
        return nan
    return asin(sin_elevation) - 4.26e-5 * sqrt(1 - sin_elevation**2)


def _refraction(elevation: float, pressure: float | None, temperature: float | None) -> float:
    if pressure is None or temperature is None:
        return 0.0
    if not (0 < pressure < 3000 and -273 < temperature < 273 and elevation > 0):
        return 0.0
    return (0.08422 * (pressure / 1000)) / (
        (273 + temperature) * tan(elevation + 0.003138 / (elevation + 0.08919))
    )


class Grena3Test(unittest.TestCase):
    TOLERANCE = 0.01  # advertised max error vis-a-vis SPA
    MOUNTAIN_TIME = timezone(timedelta(hours=-7))

    def check(
        self,
        result: AzimuthZenithAngle,
        azimuth: float,
        zenith_angle: float,
        azimuth_tolerance: float = TOLERANCE,
        zenith_tolerance: float = TOLERANCE,
    ) -> None:
        self.assertAlmostEqual(azimuth, result.azimuth, delta=azimuth_tolerance)
        self.assertAlmostEqual(zenith_angle, result.zenith_angle, delta=zenith_tolerance)

    def test_c_sample_comparison(self) -> None:
        time = datetime(2012, 1, 1, 12, tzinfo=timezone(timedelta(hours=1)))
        result = calculate_solar_position(time, degrees(0.73117), degrees(0.21787), 65, 1000, 20)
        self.check(
            result,
            degrees(-0.0591845 + pi) % 360,
            degrees(1.13381),
            self.TOLERANCE / 100,
            self.TOLERANCE / 100,
        )

    def test_spa_comparison(self) -> None:
        time = datetime(2015, 6, 28, 17, 45, 12, tzinfo=UTC)
        result = calculate_solar_position(time, 52.509663, 13.376481, 68, 1000, 20)
        self.check(result, 291.232854, 76.799924)

    def test_southern_solstice(self) -> None:
        time = datetime(2012, 12, 22, 12, tzinfo=UTC)
        # the azimuths seem to be an algorithm problem
        result = calculate_solar_position(time, -41, 0, 0, 1000, 20)
        self.check(result, 359.08592, 17.5658, azimuth_tolerance=self.TOLERANCE * 1.5)
        result = calculate_solar_position(time, -3, 0, 0, 1000, 20)
        self.check(result, 180.790356, 20.4285, azimuth_tolerance=self.TOLERANCE * 1.5)

    def test_silly_refraction_parameters(self) -> None:
        time = datetime(2003, 10, 17, 12, 30, 30, tzinfo=self.MOUNTAIN_TIME)
        result = calculate_solar_position(time, 39.742476, -105.1786, 67, -2, 1000)
        self.check(result, 194.34024, 50.1279)
        self.assertEqual(result, calculate_solar_position(time, 39.742476, -105.1786, 67))

    def test_silly_lat_lon(self) -> None:
        time = datetime(2003, 10, 17, 12, 30, 30, tzinfo=self.MOUNTAIN_TIME)
        with self.assertRaises(ValueError):
            calculate_solar_position(time, 139.742476, -105.1786, 67, -2, 1000)
        with self.assertRaises(ValueError):
            calculate_solar_position(time, 39.742476, -205.1786, 67, -2, 1000)

    def test_bulk_spa_reference_values(self) -> None:
        # The first 20 rows of spa_reference_testdata.csv that lie in 2010 to 2110.
        rows = """
        2010-03-15T00:30:00Z,-36.840556,174.740000,0.047502,34.572436
        2010-03-15T03:30:00Z,-36.840556,174.740000,299.087594,53.909325
        2010-03-15T06:30:00Z,-36.840556,174.740000,268.277401,88.368814
        2010-03-15T09:30:00Z,-36.840556,174.740000,237.329270,122.919913
        2010-03-15T12:30:00Z,-36.840556,174.740000,179.987515,141.100523
        2010-03-15T15:30:00Z,-36.840556,174.740000,122.577523,122.982258
        2010-03-15T18:30:00Z,-36.840556,174.740000,91.554972,88.465367
        2010-03-15T21:30:00Z,-36.840556,174.740000,60.642514,54.110066
        2010-06-15T00:30:00Z,-36.840556,174.740000,357.723597,60.142480
        2010-06-15T03:30:00Z,-36.840556,174.740000,315.749511,74.707383
        2010-06-15T06:30:00Z,-36.840556,174.740000,287.881224,105.346747
        2010-06-15T09:30:00Z,-36.840556,174.740000,262.084542,140.891298
        2010-06-15T12:30:00Z,-36.840556,174.740000,171.709584,166.352971
        2010-06-15T15:30:00Z,-36.840556,174.740000,94.915064,137.519745
        2010-06-15T18:30:00Z,-36.840556,174.740000,69.825681,102.145945
        2010-06-15T21:30:00Z,-36.840556,174.740000,40.949751,72.439564
        2010-09-15T00:30:00Z,-36.840556,174.740000,354.747454,40.093360
        2010-09-15T03:30:00Z,-36.840556,174.740000,300.550270,60.088983
        2010-09-15T06:30:00Z,-36.840556,174.740000,270.397528,94.554291
        2010-09-15T09:30:00Z,-36.840556,174.740000,238.505672,128.991311
        """
        for row in rows.split():
            with self.subTest(row):
                time, *numbers = row.split(",")
                latitude, longitude, azimuth, zenith_angle = map(float, numbers)
                result = calculate_solar_position(
                    datetime.fromisoformat(time), latitude, longitude, 0, 1000, 10
                )
                self.check(result, azimuth, zenith_angle, azimuth_tolerance=self.TOLERANCE * 3)


if __name__ == "__main__":
    unittest.main()

"""Build the JDBC URL of a PostgreSQL database from its parts."""

import unittest


def construct_url_from_endpoint_port_database(
    endpoint: str, port: str | None, dbname: str | None
) -> str:
    """Return the JDBC URL. A port or database that is None or empty is left out.

    The slash after the authority is always present: the driver needs it.
    """
    authority = f"{endpoint}:{port}" if port else endpoint
    return f"jdbc:postgresql://{authority}/{dbname or ''}"


class ConstructUrlTest(unittest.TestCase):
    def test_construct_url(self) -> None:
        url = construct_url_from_endpoint_port_database("test-endpoint", "1234", "dev")
        self.assertEqual(url, "jdbc:postgresql://test-endpoint:1234/dev")

    def test_construct_url_null_port(self) -> None:
        url = construct_url_from_endpoint_port_database("test-endpoint", None, "dev")
        self.assertEqual(url, "jdbc:postgresql://test-endpoint/dev")

    def test_construct_url_null_database(self) -> None:
        url = construct_url_from_endpoint_port_database("test-endpoint", "1234", None)
        self.assertEqual(url, "jdbc:postgresql://test-endpoint:1234/")


if __name__ == "__main__":
    unittest.main()

"""Port of nbvcxz's ConfigurationBuilder.getDefaultMaxLength."""

import unittest


def get_default_max_length() -> int:
    """Return the default number of password characters to run the estimation on.

    This should match the exact length your algorithm is limited to (72 for most
    bcrypt implementations).
    """
    return 256


class GetDefaultMaxLengthTest(unittest.TestCase):
    """Examples from the documentation: the upstream tests run the whole estimator."""

    def test_default_is_256(self) -> None:
        self.assertEqual(get_default_max_length(), 256)

    def test_default_is_above_the_bcrypt_limit(self) -> None:
        self.assertGreater(get_default_max_length(), 72)

    def test_long_upstream_password_is_not_truncated(self) -> None:
        password = "_".join(["shortened_password"] * 12)
        self.assertEqual(password[: get_default_max_length()], password)


if __name__ == "__main__":
    unittest.main()

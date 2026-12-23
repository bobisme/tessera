"""Classify the initial byte of a CBOR "special" item (major type 7)."""

import unittest
from enum import Enum, auto


class CborException(Exception):
    """The data is not CBOR that this library can handle."""


class SpecialType(Enum):
    SIMPLE_VALUE = auto()
    SIMPLE_VALUE_NEXT_BYTE = auto()
    IEEE_754_HALF_PRECISION_FLOAT = auto()
    IEEE_754_SINGLE_PRECISION_FLOAT = auto()
    IEEE_754_DOUBLE_PRECISION_FLOAT = auto()
    BREAK = auto()

    @classmethod
    def of_byte(cls, b: int) -> SpecialType:
        """Return the type named by the low five bits of b.

        Raises CborException for the unallocated values 28, 29 and 30.
        """
        match b & 31:
            case 24:
                return cls.SIMPLE_VALUE_NEXT_BYTE
            case 25:
                return cls.IEEE_754_HALF_PRECISION_FLOAT
            case 26:
                return cls.IEEE_754_SINGLE_PRECISION_FLOAT
            case 27:
                return cls.IEEE_754_DOUBLE_PRECISION_FLOAT
            case 28 | 29 | 30:
                raise CborException(f"Not implemented special type {b}")
            case 31:
                return cls.BREAK
            case _:
                return cls.SIMPLE_VALUE


class SpecialTypeTest(unittest.TestCase):
    def test_should_detect_unallocated_28(self) -> None:
        with self.assertRaises(CborException):
            SpecialType.of_byte(28)

    def test_should_detect_unallocated_29(self) -> None:
        with self.assertRaises(CborException):
            SpecialType.of_byte(29)

    def test_should_detect_unallocated_30(self) -> None:
        with self.assertRaises(CborException):
            SpecialType.of_byte(30)


if __name__ == "__main__":
    unittest.main()

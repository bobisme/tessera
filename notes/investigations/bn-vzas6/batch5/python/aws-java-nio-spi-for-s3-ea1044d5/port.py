"""Port of `S3FileSystem.getRootDirectories` from aws-java-nio-spi-for-s3."""

import unittest
from collections.abc import Iterable
from dataclasses import dataclass
from typing import Self
from urllib.parse import urlsplit

SCHEME = "s3"
PATH_SEPARATOR = "/"

# What Java's String.trim removes: every character up to and including the space.
TRIMMED = "".join(map(chr, range(ord(" ") + 1)))


@dataclass(frozen=True)
class S3Path:
    file_system: S3FileSystem
    path: str

    @classmethod
    def get_path(cls, file_system: S3FileSystem, first: str, *more: str) -> Self:
        """Join the parts with single separators; a separator at either end stays."""
        first = first.strip(TRIMMED)
        if more and not first:
            raise ValueError("The first element of the path may not be empty when more exists")
        first = first.removeprefix(f"{SCHEME}:/")
        if not first.strip(TRIMMED):
            if more:
                raise ValueError(
                    "The first element of the path may not be null or empty when more exists"
                )
            return cls(file_system, "")

        joined = PATH_SEPARATOR.join([first, *filter(None, more)])
        path = PATH_SEPARATOR.join(filter(None, joined.split(PATH_SEPARATOR)))
        if joined.endswith(PATH_SEPARATOR):
            path += PATH_SEPARATOR
        if joined.startswith(PATH_SEPARATOR) and not path.startswith(PATH_SEPARATOR):
            path = PATH_SEPARATOR + path
        return cls(file_system, path)

    def __str__(self) -> str:
        return self.path


class S3FileSystem:
    def __init__(self, uri: str) -> None:
        parts = urlsplit(uri)
        assert parts.scheme == SCHEME
        self.bucket_name = parts.netloc

    def get_root_directories(self) -> Iterable[S3Path]:
        """A bucket has exactly one root directory."""
        return (S3Path.get_path(self, PATH_SEPARATOR),)


class S3FileSystemTest(unittest.TestCase):
    def test_get_root_directories(self) -> None:
        file_system = S3FileSystem("s3://mybucket/some/path/to/object.txt")
        root_directories = file_system.get_root_directories()
        self.assertIsNotNone(root_directories)
        self.assertEqual([str(path) for path in root_directories], [PATH_SEPARATOR])


if __name__ == "__main__":
    unittest.main()

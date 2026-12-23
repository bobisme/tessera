"""Port of CommandNew.highestIndex, wellFormedADR and toInt from adoble/adr-j."""

import re
import tempfile
import unittest
from pathlib import Path

MAX_ID_LENGTH = 4

# A well-formed ADR file name is dddd-*, where d is a digit.
_WELL_FORMED_ADR = re.compile(rf"(\d{{{MAX_ID_LENGTH}}})-")


class ADRException(Exception):
    pass


def highest_index(adr_path: Path) -> int:
    """Return the highest index of the ADRs in a directory, or 0 if it has none."""
    try:
        names = [path.name for path in adr_path.iterdir()]
    except OSError as error:
        raise ADRException("FATAL: Unable to determine the indexes of the ADRs.") from error

    matches = map(_WELL_FORMED_ADR.match, names)
    return max((int(match[1]) for match in matches if match), default=0)


class CommandNewTest(unittest.TestCase):
    def setUp(self) -> None:
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.docs = Path(directory.name)
        self.new("Record architecture decisions")  # `adr init` creates this one

    def new(self, title: str) -> str:
        """The part of `adr new` that uses the index: create the next file."""
        name = f"{highest_index(self.docs) + 1:04}-{title.lower().replace(' ', '-')}.md"
        (self.docs / name).touch(exist_ok=False)
        return name

    def test_simple_command(self) -> None:
        self.new("This is a test architecture decision")
        self.assertTrue((self.docs / "0002-this-is-a-test-architecture-decision.md").exists())

    def test_many_adrs(self) -> None:
        titles = [
            "another test architecture decision",
            "yet another test architecture decision",
            "and still the adrs come",
            "to be superseded",
            "some functional name",
            "something to link to",
            "a very important decision",
        ]
        for title in titles:
            self.new(title)
        expected = {"0001-record-architecture-decisions.md"} | {
            f"{index:04}-{title.replace(' ', '-')}.md" for index, title in enumerate(titles, 2)
        }
        self.assertEqual({path.name for path in self.docs.iterdir()}, expected)

    def test_other_files_in_adr_directory(self) -> None:
        self.new("Test architecture decision 1")
        self.new("Test architecture decision 2")
        (self.docs / "other_doc.md").touch()
        self.assertEqual(self.new("New decision"), "0004-new-decision.md")
        (self.docs / "images").mkdir()
        self.assertEqual(self.new("Another decision"), "0005-another-decision.md")


if __name__ == "__main__":
    unittest.main()

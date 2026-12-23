"""Port of ConfigMe's CommentsConfiguration.setComment."""

import unittest
from collections.abc import Mapping, MutableMapping, Sequence
from types import MappingProxyType


class CommentsConfiguration:
    def __init__(self, comments: MutableMapping[str, Sequence[str]] | None = None) -> None:
        """Store comments in the given mapping, or in a new one."""
        self._comments = {} if comments is None else comments

    def set_comment(self, path: str, *comment_lines: str) -> None:
        """Set the comment lines for the path.

        If the path already had some, they are still replaced, and then
        RuntimeError is raised.
        """
        replaced = path in self._comments
        self._comments[path] = comment_lines
        if replaced:
            raise RuntimeError(f"Comment lines already exists for the path '{path}'")

    def get_all_comments(self) -> Mapping[str, Sequence[str]]:
        """Return a read-only view of all comments."""
        return MappingProxyType(self._comments)


class CommentsConfigurationTest(unittest.TestCase):
    def test_should_throw_for_existing_path(self) -> None:
        conf = CommentsConfiguration()
        conf.set_comment("config.me", "Old", "Comments", "1", "2", "3")
        with self.assertRaises(RuntimeError) as caught:
            conf.set_comment("config.me", "New Comment")
        self.assertEqual(
            str(caught.exception), "Comment lines already exists for the path 'config.me'"
        )
        self.assertEqual(conf.get_all_comments(), {"config.me": ("New Comment",)})

    def test_should_override_existing_comment(self) -> None:
        conf = CommentsConfiguration()
        conf.set_comment("com.acme", "Acme comment test")
        conf.set_comment("other.path", "Some other", "path I am", "adding")
        with self.assertRaises(RuntimeError) as caught:
            conf.set_comment("com.acme", "Acme new comment", "1, 2, 3")
        self.assertEqual(
            str(caught.exception), "Comment lines already exists for the path 'com.acme'"
        )
        self.assertEqual(
            conf.get_all_comments(),
            {
                "com.acme": ("Acme new comment", "1, 2, 3"),
                "other.path": ("Some other", "path I am", "adding"),
            },
        )

    def test_should_return_read_only_map(self) -> None:
        conf = CommentsConfiguration()
        conf.set_comment("one", "hello", "moto")
        conf.set_comment("two", "hallo", "velo")
        all_comments = conf.get_all_comments()
        self.assertIsInstance(all_comments, MappingProxyType)
        self.assertIsInstance(all_comments["one"], tuple)
        self.assertIsInstance(all_comments["two"], tuple)

    def test_should_preserve_comments_from_input_map(self) -> None:
        original: dict[str, Sequence[str]] = {"one": ["one", "1"], "two": ["two", "2"]}
        conf = CommentsConfiguration(original)
        conf.set_comment("three", "three", "3")
        all_comments = conf.get_all_comments()
        self.assertEqual(all_comments.keys(), {"one", "two", "three"})
        self.assertEqual(all_comments["two"], ["two", "2"])


if __name__ == "__main__":
    unittest.main()

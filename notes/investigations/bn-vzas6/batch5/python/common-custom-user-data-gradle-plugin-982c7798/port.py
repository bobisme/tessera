"""Turn the URI of a Git remote on GitHub or GitLab into the URL of its web page."""

import re
import unittest
from urllib.parse import quote

_GIT_REPO_URI = re.compile(
    r"""
    (?: (?:https://|git://) (?:.+:.+@)?     # a scheme, perhaps with user:password@
      | (?:ssh)?.*?@ )                      # or anything up to the user's @
    (?P<host> .*? (?:github|gitlab) .*? )
    (?: / | :[0-9]*?/ | : )                 # the port is dropped
    (?P<path> .*? )
    (?:\.git)?
    """,
    re.VERBOSE,
)

# What may stand before the path: a host name whose last label starts with a letter,
# perhaps after a user name, and perhaps followed by the start of the path.
_HOST = re.compile(
    r"""
    (?: [\w.!~*'();&=+$,-]* @ )?
    (?: [a-z0-9] (?:[a-z0-9-]*[a-z0-9])? \. )*
    [a-z] (?:[a-z0-9-]*[a-z0-9])? \.?
    (?: / (?: [\w/;:@&=+$,.!~*'()-] | %[0-9a-f]{2} )* )?
    """,
    re.VERBOSE | re.IGNORECASE | re.ASCII,
)

# ASCII that a path must escape, and every space and control character beyond ASCII.
_ILLEGAL_IN_PATH = re.compile(r"[^!$&-;=@A-Z_a-z~\x80-\U0010ffff]|[\x80-\x9f]|\s")


def to_web_repo_uri(git_repo_uri: str) -> str | None:
    """Return the https URL of the repository's page.

    None means that this is not a GitHub or GitLab remote, or has no valid host.
    """
    match = _GIT_REPO_URI.fullmatch(git_repo_uri)
    if match is None:
        return None
    return _https_uri(match["host"], "/" + match["path"].removeprefix("/"))


def _https_uri(host: str, path: str) -> str | None:
    if not _HOST.fullmatch(host):
        return None
    return f"https://{host}{_ILLEGAL_IN_PATH.sub(lambda char: quote(char[0]), path)}"


class ToWebRepoUriTest(unittest.TestCase):
    def test_to_web_repo_uri(self) -> None:
        for host in ("github", "gitlab"):
            for uri in (
                "https://{}.com/acme-inc/my-project",
                "https://{}.com:443/acme-inc/my-project",
                "https://user:secret@{}.com/acme-inc/my-project",
                "ssh://git@{}.com/acme-inc/my-project.git",
                "ssh://git@{}.com:22/acme-inc/my-project.git",
                "git://{}.com/acme-inc/my-project.git",
                "git@{}.com/acme-inc/my-project.git",
            ):
                with self.subTest(host=host, uri=uri):
                    self.assertEqual(
                        to_web_repo_uri(uri.format(host)),
                        f"https://{host}.com/acme-inc/my-project",
                    )

    def test_to_web_repo_uri_enterprise_uri(self) -> None:
        for host in ("github", "gitlab"):
            for uri in (
                "https://{}.acme.com/acme-inc/my-project",
                "git@{}.acme.com/acme-inc/my-project.git",
            ):
                with self.subTest(host=host, uri=uri):
                    self.assertEqual(
                        to_web_repo_uri(uri.format(host)),
                        f"https://{host}.acme.com/acme-inc/my-project",
                    )


if __name__ == "__main__":
    unittest.main()

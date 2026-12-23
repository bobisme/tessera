"""Parse the appversion tag of an Amazon machine image named by Netflix's rules."""

import re
import unittest
from dataclasses import dataclass
from typing import Self

_NAME = r"[-a-zA-Z0-9._~^]+"

# For example, all of these are valid:
#   subscriberha-1.0.0-586499
#   subscriberha-1.0.0-586499.h150
#   subscriberha-1.0.0-586499.h150/WE-WAPP-subscriberha/150
#   subscriberha-1.0.0-h150.586499~focal
_APP_VERSION = re.compile(
    rf"""
    (?P<package> {_NAME} )
    - (?P<version> [0-9.a-zA-Z~]+ )
    - (?P<first> \w+ ) (?: \. (?P<second> \w+ ) )?
    (?: ~ {_NAME} )?
    (?: / (?P<job> {_NAME} ) / [0-9]+ )?
    """,
    re.VERBOSE | re.ASCII,
)


@dataclass(frozen=True)
class AppVersion:
    package_name: str
    version: str
    build_job_name: str | None
    build_number: str | None
    commit: str | None

    @classmethod
    def parse_name(cls, ami_name: str | None) -> Self | None:
        """Return the parts of an appversion tag, or None if it is not one."""
        if ami_name is None:
            return None
        match = _APP_VERSION.fullmatch(ami_name)
        if match is None:
            return None
        # The commit came first while it was a Perforce number that sorted. Newer
        # tags put the build first, marked with an "h" for Hudson.
        commit, build = match["first"], match["second"]
        if commit.startswith("h"):
            commit, build = build, commit
        return cls(
            package_name=match["package"],
            version=match["version"],
            build_job_name=match["job"],
            build_number=build[1:] if build is not None else None,
            commit=commit,
        )


class AppVersionTest(unittest.TestCase):
    def test_parsing(self) -> None:
        # tag, package name, version, commit, build number, build job
        cases = [
            ("appName-0.1-9b3bc237.h150", "appName", "0.1", "9b3bc237", "150", None),
            ("appName-0.1-9b3bc237.h150", "appName", "0.1", "9b3bc237", "150", None),
            ("appName-0.1-h150.9b3bc237~focal", "appName", "0.1", "9b3bc237", "150", None),
            ("appName-0.1-h150.9b3bc237~focal/mybuild/150", "appName", "0.1", "9b3bc237", "150", "mybuild"),
            ("appName-0.1b34-9b3bc237.h150", "appName", "0.1b34", "9b3bc237", "150", None),
            ("appName-0.1-1630379", "appName", "0.1", "1630379", None, None),
            ("appName-0.1-1", "appName", "0.1", "1", None, None),
            ("appName-0.1-abcd6789", "appName", "0.1", "abcd6789", None, None),
            ("appName-0.1~rc.1-1630379", "appName", "0.1~rc.1", "1630379", None, None),
            ("appName-0.1~dev.1-9b3bc237.h150", "appName", "0.1~dev.1", "9b3bc237", "150", None),
            ("appName-0.1~dev.1-h150.9b3bc237~focal", "appName", "0.1~dev.1", "9b3bc237", "150", None),
            ("appName-0.1~dev.3.uncommitted-h0.54f3416", "appName", "0.1~dev.3.uncommitted", "54f3416", "0", None),
            ("testApp-1.3.0-h196/mybuild/196", "testApp", "1.3.0", None, "196", "mybuild"),
            ("testApp-1.3.0-h196.9b3bc237/mybuild/196", "testApp", "1.3.0", "9b3bc237", "196", "mybuild"),
            ("testApp-1.3.0~dev.5.uncommitted-h196.9b3bc237/mybuild/196", "testApp", "1.3.0~dev.5.uncommitted", "9b3bc237", "196", "mybuild"),
            ("sub-1.0.0-586499", "sub", "1.0.0", "586499", None, None),
            ("sub-1.0.0-586499.h150", "sub", "1.0.0", "586499", "150", None),
            ("sub-1.0.0-586499.h150/WE-WAPP-sub/150", "sub", "1.0.0", "586499", "150", "WE-WAPP-sub"),
            ("sub-1.0.0b4-586499.h150/WE-WAPP-sub/150", "sub", "1.0.0b4", "586499", "150", "WE-WAPP-sub"),
            ("sub-1.0.0b3-586499.h150", "sub", "1.0.0b3", "586499", "150", None),
            ("sub-1.0.0B3-586499.h150", "sub", "1.0.0B3", "586499", "150", None),
            ("sub-1.2~rc.2-h78.67ee1291/WE-WAPP-sub.nxt/78", "sub", "1.2~rc.2", "67ee1291", "78", "WE-WAPP-sub.nxt"),
            ("sub-1.2-h78.67ee1291/WE-WAPP-sub.nxt/78", "sub", "1.2", "67ee1291", "78", "WE-WAPP-sub.nxt"),
            ("my-app-0.0.1~snapshot.202009092025-h108.2258259", "my-app", "0.0.1~snapshot.202009092025", "2258259", "108", None),
            ("my-app-0.0.1~snapshot.202009092025-h108.2258259/MY-J-JOB/108", "my-app", "0.0.1~snapshot.202009092025", "2258259", "108", "MY-J-JOB"),
        ]
        for tag, package_name, version, commit, build_number, build_job in cases:
            with self.subTest(tag):
                self.assertEqual(
                    AppVersion.parse_name(tag),
                    AppVersion(package_name, version, build_job, build_number, commit),
                )


if __name__ == "__main__":
    unittest.main()

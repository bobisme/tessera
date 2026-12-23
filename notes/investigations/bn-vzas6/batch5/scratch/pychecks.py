"""One check for each verdict on a Python workaround."""
import dataclasses
import math
import re
import unittest
import urllib.parse
from datetime import date, datetime
from decimal import Decimal


def attempt(label, f):
    try:
        print(label, "->", repr(f()))
    except Exception as e:
        print(label, "->", type(e).__name__, e)


attempt("float(10**400)", lambda: float(10**400))
attempt("10**400 compared with 1.5 directly", lambda: sorted([10**400, 1.5, -(10**400)])[1])
attempt("isfinite(10**400)", lambda: math.isfinite(10**400))
attempt("10**400 != 0 needs no conversion", lambda: 10**400 != 0)
attempt("Decimal('NaN') != 0", lambda: Decimal("NaN") != 0)
attempt("cmp", lambda: eval("cmp(1, 2)"))
attempt("(a > b) - (a < b) is a comparison in one line", lambda: (3 > 2) - (3 < 2))
attempt("math.polynomial", lambda: getattr(math, "polynomial"))
attempt("asin(1.0000000000000002)", lambda: math.asin(1.0000000000000002))
attempt("asin(min(1, s))", lambda: math.asin(min(1.0, 1.0000000000000002)))
attempt("date(-400, 1, 1)", lambda: date(-400, 1, 1))
attempt("strip no-break space", lambda: "\u00a0a\u0001 ".strip())
attempt("isspace of no-break space", lambda: "\u00a0".isspace())
attempt("'a,,'.split", lambda: "a,,".split(","))
attempt("split by empty", lambda: "abc".split(""))
attempt("slice past the end", lambda: "ab"[1:9])
attempt("quote keeps slash, escapes ü", lambda: urllib.parse.quote("/a b/ü%:@", safe="/:@&=+$,;!*'()"))
attempt("urlunsplit bad host", lambda: urllib.parse.urlunsplit(("https", "my github.com", "/a b%", "", "")))
attempt("unquote_plus errors", lambda: urllib.parse.unquote_plus("a%FFb", errors="backslashreplace"))
attempt("$ before U+2028", lambda: re.search(r"a$", "a\u2028"))
attempt("frozendict", lambda: eval("frozendict()"))
attempt("rf braces", lambda: (lambda N: rf"\d{N}")(4))
attempt("rf with concatenation", lambda: (lambda N: r"(\d{%d})-" % N)(4))
attempt("naive datetime", lambda: datetime(2020, 1, 1).utcoffset())
attempt("dict.setdefault cannot replace", lambda: {"a": 1}.setdefault("a", 2))
attempt("from as a name", lambda: compile("def from(x): pass", "x", "exec"))


class T(unittest.TestCase):
    def exact(self, text):
        with self.assertRaisesRegex(ValueError, rf"\A{re.escape('a.b')}\Z"):
            raise ValueError(text)


for text in ("a.b", "a.bc", "axb"):
    attempt(f"assertRaisesRegex exact {text}", lambda: T("exact").exact(text))


@dataclasses.dataclass(frozen=True)
class F:
    d: dict


attempt("hash of a frozen dataclass with a dict", lambda: hash(F({})))


class C:
    try:
        NULL = C()
    except NameError as e:
        print("class in its own body ->", e)

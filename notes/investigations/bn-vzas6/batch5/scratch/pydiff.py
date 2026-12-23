"""Compare the Python ports with the models."""
import random

from models import br, percent_plus_decode, port, wrap

r = random.Random(1)


def attempt(f):
    try:
        return f()
    except Exception as e:
        return type(e).__name__


ww = port("word-wrap-e59eedf0")
bad = 0
for _ in range(100000):
    t = "".join(r.choice("abc\u00e9  \n\r\t,.-(1\u00a0\u2003\"") for _ in range(r.randint(0, 25)))
    mw = r.randint(1, 9)
    h = r.random() < 0.5
    b = r.random() < 0.5
    ex = r.choice([None, "", "-1"])
    e = ww.SPECIAL_WORD_CHARS_SET_DEFAULT if ex is None else set(ex)
    builder = ww.from_text(t).max_width(mw).insert_hyphens(h).break_words(b)
    if ex is not None:
        builder.extra_word_chars(ex)
    want, got = attempt(lambda: wrap(t, mw, e, h, b)), attempt(builder.wrap)
    if want != got:
        bad += 1
        if bad < 4:
            print("wrap", repr(t), mw, h, b, ex, repr(want), repr(got))
print("word-wrap bad", bad)

jw = port("jwarc-d47a479c")
PIECES = "%41 %FF %E2 %98 %83 %ED %A0 %80 %F0 %90 %C3 a + %z %4 %F4 %E0 %C0".split()
bad = 0
for _ in range(50000):
    t = "".join(r.choice(PIECES) for _ in range(r.randint(0, 7)))
    want, got = percent_plus_decode(t), jw.percent_plus_decode(t)
    if want != got:
        bad += 1
        if len(t) < 13 and bad < 400:
            print("jwarc", t, want, got)
print("jwarc bad", bad)

mk = port("markedj-2dce74e1")
bad = 0
for _ in range(100000):
    t = "".join(r.choice(" \\\n\r\u2028\x85a\u00a0\x1c") for _ in range(r.randint(0, 7)))
    if r.random() < 0.7:
        t = r.choice(["  \n", "\\\n"]) + t
    bad += br(t) != mk.find_first(mk.INLINE_BR, t)
print("markedj bad", bad)

g = port("common-custom-user-data-gradle-plugin-982c7798").to_web_repo_uri
for u in open("urls.txt", encoding="utf-8").read().split("\n"):
    print("gradle", u, "=>", g(u))

d = port("dotenv-java-bbfbcfa6")
for line in ["a=b # c\u2028d", "a=b#c\rd", 'a="b" # c', 'a="', 'a="p"q" # c']:
    print("dotenv", ascii(line), attempt(lambda: d.DotenvParser(lambda: [line]).parse()))

s = port("Simple-DSL-7d81cd9e")
for sep, v in [(",", ",a,,b,,"), (",", ","), (",", ""), ("ab", "xabyab"), ("", "abc")]:
    o = []
    s.add_value(s.DslArg("n", sep), v, o)
    print("dsl", repr(sep), repr(v), o)
for a, b in ["\u212ak", "\u017fs", "\u00df\u1e9e", "\u0131i", "\u0130i", "\u03a3\u03c2", "\u01c5\u01c6"]:
    o = []
    print("case", a, b, attempt(lambda: s.add_value(s.DslArg("n", None, [a]), b, o)))

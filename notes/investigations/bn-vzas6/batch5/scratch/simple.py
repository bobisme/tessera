"""Inputs beyond the tests for the short ports, in both languages, and three questions about jwarc."""
import codecs
import random
import urllib.parse

from models import java_decode, port
from tdiff import run, source

r = random.Random(4)
SEQ = "use std.seq as seq\n"
MAIN = "mainX(xs: Seq {}, want: Seq String) → Seq (Int, String, String) ← filter(((_, a, b)) ↦ a ≠ b, map(((i, x)) ↦ (i, show(x), want[i]), seq.enumerate(xs)))"


def both(name, id, kind, body, xs, want, uses=SEQ):
    run("s_" + name, uses + source(id) + f"\n\nshow(x: {kind}) → String ←\n  {body}\n", MAIN.format(kind if kind[0] == "(" else f"({kind})"), [xs, want])


m = port("cbor-java-cabd70d0")
want = []
for b in range(256):
    try:
        want.append(m.SpecialType.of_byte(b).name.replace("_", "").lower())
    except m.CborException as e:
        want.append(str(e))
both("cbor", "cbor-java-cabd70d0", "Int", 'match ofByte(x)\n    Ok(k) → match k\n      SimpleValue → "simplevalue"\n      SimpleValueNextByte → "simplevaluenextbyte"\n      Ieee754HalfPrecisionFloat → "ieee754halfprecisionfloat"\n      Ieee754SinglePrecisionFloat → "ieee754singleprecisionfloat"\n      Ieee754DoublePrecisionFloat → "ieee754doubleprecisionfloat"\n      Break → "break"\n    Err(e) → e', list(range(256)), want)

m = port("dataframe-ec-12af9919")
name = next(n for n in dir(m) if n == "StringValue")
xs = ["", "a'b", "a\"b'c", "\n\\", "é\""]
both("dataframe", "dataframe-ec-12af9919", "String", "asStringLiteral(x)", xs, [getattr(m, name)(x).as_string_literal() for x in xs])

m = port("aws-secretsmanager-jdbc-d25e52d6")
f = next(getattr(m, n) for n in dir(m) if n.startswith("construct_url"))
xs = [["h", p, d] for p in (None, "", "1") for d in (None, "", "d/x?y")]
print("python jdbc", [f(*x) for x in xs])
run("s_jdbc", source("aws-secretsmanager-jdbc-d25e52d6"), "mainX(xs: Seq (String, Option String, Option String)) → Seq String ← map(((e, p, d)) ↦ constructUrlFromEndpointPortDatabase(e, p, d), xs)", [[["h", p and {"Some": p}, d] for _, p, d in xs[:1]]])

m = port("graphql-java-annotations-183752ce")
print("python cast", [m.cast_to_boolean(x) for x in ("TRUE", " true", "False", "", 0.0, -0.0, 5e-324, -1, [], None)])
run("s_cast", source("graphql-java-annotations-183752ce"), "mainX(n: Int) → Seq (Option Bool) ← map(castToBoolean, [StringValue(\"TRUE\"), StringValue(\" true\"), StringValue(\"False\"), StringValue(\"\"), RealValue(0.0), RealValue(-0.0), RealValue(0.000001), IntValue(-1), OtherValue])", 0)

m = port("urnlib-106be8d1")
print("python urn", [str(m.RQF_RFC8141(*a)) for a in (({}, {"a": ""}, ""), ({"b": "1"}, {}, "#"))])
run("s_urn", source("urnlib-106be8d1"), 'mainX(n: Int) → Seq String ← [toString(⟨resolutionParameters: mapFromEntries([]) ∥ queryParameters: mapFromEntries([("a", "")]) ∥ fragment: ""⟩), toString(⟨resolutionParameters: mapFromEntries([("b", "1")]) ∥ queryParameters: mapFromEntries([]) ∥ fragment: "#"⟩)]', 0)

m = port("ConfigMe-aa91a6b3")
c = m.CommentsConfiguration()
c.set_comment("a")
try:
    c.set_comment("a", "x")
except RuntimeError as e:
    print("python comments", e, dict(c.get_all_comments()))
run("s_comments", source("ConfigMe-aa91a6b3"), 'mainX(n: Int) → ⟨comments: Comments ∥ outcome: Result Unit String⟩ ← setComment(setComment(mapFromEntries([]), "a", []).comments, "a", ["x"])', 0)

m = port("ensembler-60ec3bf0")
from datetime import UTC, datetime
e = m.Ensemble("n", datetime(2020, 1, 1, tzinfo=UTC))
e.accepted_by(m.MemberId(1)); e.declined_by(m.MemberId(2)); e.join_as_spectator(m.MemberId(3)); e.join_as_spectator(m.MemberId(3)); e.join_as_spectator(m.MemberId(1))
print("python ensemble", e.accepted_members, e.declined_members, e.spectators)
run("s_ensemble", source("ensembler-60ec3bf0"), "mainX(n: Int) → Ensemble ← joinAsSpectator(joinAsSpectator(joinAsSpectator(⟨newEnsemble() ∥ membersWhoAccepted: setFromItems([MemberId(1)]) ∥ membersWhoDeclined: setFromItems([MemberId(2)])⟩, MemberId(3)), MemberId(3)), MemberId(1))", 0)

m = port("Leetcode-2110c6b0")
T = m.TreeNode
print("python lca", m.lowest_common_ancestor(None, T(1), T(2)), m.lowest_common_ancestor(T(5, T(3)), T(1), T(2)))
run("s_lca", source("Leetcode-2110c6b0"), "mainX(n: Int) → Seq (Option TreeNode) ← [lowestCommonAncestor(None(), leaf(1), leaf(2)), lowestCommonAncestor(Some(TreeNode(⟨left: Some(leaf(3)) ∥ val: 5 ∥ right: None()⟩)), leaf(1), leaf(2))]", 0)

m = port("adr-j-7fe616c5")
print("python adr", [bool(m._WELL_FORMED_ADR.match(n)) for n in ("0007-", "0009", "00012-x", "123-4x", "9998-a-b", "x0001-")])

m = port("aws-java-nio-spi-for-s3-ea1044d5")
print("python s3", [str(p) for p in m.S3FileSystem("s3://b.c-d").get_root_directories()])
run("s_s3", source("aws-java-nio-spi-for-s3-ea1044d5"), 'mainX(s: String) → Seq S3Path ← getRootDirectories(s)', ["b.c-d"])

m = port("word-wrap-e59eedf0")
print("python wrap", sorted(m.from_text("x").include_extra_word_chars("é!é")._extra_word_chars - m.SPECIAL_WORD_CHARS_SET_DEFAULT))
run("s_wrap", source("word-wrap-e59eedf0"), 'mainX(s: String) → Set Rune ← collections.setDifference(includeExtraWordChars(from("x"), s).extraWordChars, from("").extraWordChars)', ["é!é"])

# jwarc: is the length of the malformed part needed when text keeps its order?
def ordered(b, whole):
    out = ""
    while b:
        text, size, at = java_decode(b)
        size = size if whole else min(size, 1)
        out += text + "".join(f"%{x:02x}" for x in b[at:at + size])
        b = b[at + size:]
    return out


codecs.register_error("percentescape", lambda e: ("".join(f"%{x:02x}" for x in e.object[e.start:e.end]), e.end))
bytes_ = [0x41, 0xFF, 0xE2, 0x98, 0x83, 0xED, 0xA0, 0x80, 0xF0, 0x90, 0xC3, 0xF4, 0xE0, 0xC0]
differ = handler = 0
for _ in range(50000):
    b = bytes(r.choice(bytes_) for _ in range(r.randint(0, 8)))
    differ += ordered(b, True) != ordered(b, False)
    quoted = "".join(f"%{x:02X}" for x in b)
    handler += urllib.parse.unquote_plus(quoted, errors="percentescape") != ordered(b, True)
print("in order: whole malformed part against one byte at a time, differences:", differ)
print("in order: unquote_plus with a registered error handler, differences:", handler)

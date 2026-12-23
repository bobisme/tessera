"""Write review.json and print the counts and lists that review.md needs."""
import collections
import json

from models import B

GEN, AVO, NOT = "genuine", "avoidable", "not-a-workaround"
S = "review/scratch/"


def w(wanted, author, verdict, kind, cost, java, why, evidence):
    """`author` is the recorded cost, or None if the author did not record it."""
    return {"wanted": wanted, "recorded": author is not None, "author_cost": author, "verdict": verdict,
            "kind": kind, "cost": cost, "java_only": java, "why": why, "evidence": S + evidence}


TRIM_T = ("text.trimWhere(rune ↦ rune ≤ ' ', value)", "large", GEN, "library", "large", True,
          "std.text.trim removes Unicode white space and no function takes a chosen set. Only Java's trim removes exactly U+0000 to U+0020; a new program would call text.trim.", "missing.py")
RAW_T = "There are no raw strings, so every backslash of a pattern is doubled."
TRIM_P = "str.strip() removes U+00A0 and keeps U+0001. Only Java's trim needs exactly U+0000 to U+0020; a new program would call strip()."

tessera = {
    "ConfigMe-7bf10c51": (True, "2,000 random lists of paths give the same result as the Python port. Listed: entries after an error.", [
        w("match parts with only [last] and [name, ..rest]", "small", GEN, "language", "small", False,
          "The arm for [] is demanded although splitOn never gives an empty sequence; `requires length(xs) > 0` does not lift the demand.", "specne.tes")]),
    "ConfigMe-aa91a6b3": (True, "Setting a path with no lines twice reports the error and keeps the new lines.", []),
    "EvalEx-7c39c547": (True, "2,000 random texts and columns give the same result as the Python port.", [
        w("takeWhile whose test sees the previous rune", "small", GEN, "library", "small", False,
          "No such function, and a pattern cannot look behind, so there is no shorter way.", "t/look.tes")]),
    "JSONata4Java-1485a41c": (True, "750 lists with uniform fields and 750 pairs with missing or mixed fields give the same order as the Python port.", [
        w("sortBy with a comparison function", "large", GEN, "library", "large", False,
          "sortBy takes only a key. A fold of sortBy over the fields, with two reverses for a descending one, sorts complete objects correctly, but gives another order when a field is missing: the original then goes on to the next field.", "obm.tes"),
        w("compareValues(x, y) for two Bool", "small", GEN, "language", "small", False, "Bool has no order.", "t/boolord.tes"),
        w("a JSON literal without escapes in a table row", "small", GEN, "language", "small", False, "An opening \"\"\" must be on its own line, and there are no raw strings.", "t/tb.tes"),
        w("compare(x, y), giving -1, 0 or 1", None, GEN, "library", "large", False,
          "No three-way comparison exists, so the port adds the function compareValues.", "missing.py"),
        w("json.field(name, node)", None, GEN, "library", "large", False,
          "std.json does not export a way to read one field of a Json value, so the port adds the function get.", "missing.py")]),
    "Leetcode-2110c6b0": (True, "An empty tree and a search that leaves the tree both give None, as in Python.", [
        w("p.val", None, AVO, "language", "large", False,
          "A recursive record needs a constructor around it, and then p.val is refused, so the port adds valueOf. Matching on (root, p, q) reads all three values without a helper.", "lca.tes")]),
    "Simple-DSL-7d81cd9e": (True, "Leading, inner and trailing empty parts, an empty text and U+00A0 follow the original. Letters whose case pairs differ, and an empty separator, are listed.", [
        w("text.split(value, separator) without empty parts at the end", "small", GEN, "library", "large", True,
          "The author recorded only the missing dropLastWhile, but the port adds the function split. Only Java's split drops trailing empty parts and keeps a whole empty text.", "tdiff.py"),
        w(*TRIM_T),
        w("text.equalIgnoringCase(one, value)", "small", GEN, "library", "small", False, "No comparison ignores case.", "missing.py")]),
    "adr-j-7fe616c5": (True, "Names such as 0009, 00012-x and 123-4x are ignored and 9998-a-b counts, as in the original.", [
        w("parseInt of text that is known to be digits", None, GEN, "library", "small", False,
          "parseInt returns a Result, so getOr(..., 0) adds a fallback that is never used.", "tdiff.py")]),
    "aws-java-nio-spi-for-s3-ea1044d5": (True, "Another bucket name gives the same path '/'.", []),
    "aws-secretsmanager-jdbc-d25e52d6": (True, "Without port and name the URL ends in '/', as in the original.", []),
    "cbor-java-cabd70d0": (True, "All 256 bytes agree with the Python port.", []),
    "common-custom-user-data-gradle-plugin-982c7798": (False,
        "Not listed: 'git@a:b@github.com/x/y' gives Some(\"https://a:b@github.com/x/y\"). The original passes 'a:b@github.com' as host to new URI(scheme, host, path, null). By its documentation, that class puts a host with ':' in brackets and then refuses it, so the original gives an empty Optional.", [
        w("url.build with escaping and validation", "large", GEN, "library", "large", False,
          "url.build neither escapes nor refuses a host such as 'my github.com', and url.parse does not validate.", "t/urlt.tes"),
        w("url.encodePath(path)", "large", GEN, "library", "large", True,
          "To escape exactly what java.net.URI does needs the class of characters. A new program can join url.encode of the parts between slashes in one line.", "missing.py"),
        w("a raw string for the pattern", "small", GEN, "language", "small", False, RAW_T, "t/raw.tes")]),
    "dataframe-ec-12af9919": (True, "Empty text, both kinds of quote and a line feed agree with Python.", []),
    "dotenv-java-bbfbcfa6": (False,
        "Not listed: 'a=b # c<U+2028>d' gives an entry. In Java '.' does not match U+2028, U+2029 or U+0085, so the line is malformed. The Python port has the same difference and lists it. 2,500 other random lines agree with Python.", [
        w(*TRIM_T),
        w("a raw string for the pattern", None, GEN, "language", "small", False, RAW_T, "t/raw.tes")]),
    "ensembler-60ec3bf0": (True, "Joining twice, and joining after accepting, agree with Python.", []),
    "frigga-126b52a5": (True, "3,000 random tags, 238 of them valid, agree with Python.", []),
    "graphql-java-annotations-183752ce": (True, "' true', -0.0, a tiny number and -1 agree with Python.", []),
    "java-solutions-8d81307e": (True, "1,000 random lists agree with Python.", [
        w("tuple patterns as parameters of a named function", "small", AVO, "language", "small", False,
          "A named function refuses them, but a local lambda in the fold accepts ((spans, higher), (day, price)) and is as clear.", "spans.tes")]),
    "jwarc-d47a479c": (True, "1,500 random runs of escapes agree with a model of the original, and 40 inputs with a reference Base64.", [
        w("bytes.toBase64(input)", "large", GEN, "library", "large", False, "There is no Base64.", "missing.py"),
        w("the length of a malformed part", "large", GEN, "library", "large", True,
          "The error has only an offset. The length matters only because the original writes wrong bytes before the text that precedes them; in the right order, one byte at a time gives the same text for 50,000 random inputs.", "simple.py"),
        w("Err(Utf8Error(at)) as a pattern", "small", GEN, "language", "small", False, "Refused: expected a pattern, got 'Utf8Error'.", "t/utf.tes"),
        w("bytes.toHex([byte])", "small", GEN, "language", "small", False, "Refused: expected Bytes, got Vec Byte 1.", "t/hex.tes"),
        w("decodeParts calling itself with a shorter slice", "small", GEN, "language", "large", False,
          "The recursion is refused. The replacement adds the type Parts and the function decodePart, which is large by the definition.", "t/rec.tes"),
        w("map(base64Group, seq.chunks(3, input))", "small", GEN, "library", "small", False,
          "chunks returns a Result also for a positive literal; getOr is shorter than the match but still a fallback that never runs.", "t/chunks.tes")]),
    "markedj-2dce74e1": (True, "3,000 random texts agree with a model of the original.", [
        w("(?!\\s*$)", "large", AVO, "library", "large", False,
          "Look-ahead is refused, but 'not only white space follows' equals '\\s*\\S follows', so one pattern with two groups does it without isRestBlank. With Java's rule for '$' the pattern is longer and still gives no difference in 3,000 texts.", "br_exact.tes"),
        w("a raw string for the pattern", None, GEN, "language", "small", False, RAW_T, "t/raw.tes")]),
    "nbvcxz-ee8d5c62": (True, "A constant without parameters, so there is no other input.", []),
    "solarpositioning-4d35aecb": (True, "715 months from -1999 to 2999 agree with Python within 1e-8.", [
        w("forDate: time.Date", "small", GEN, "library", "small", False, "std.time has no calendar date.", "missing.py"),
        w("assertNear in a table row", "large", AVO, "tool", "large", False,
          "A table row cannot use assertNear, but a test block can hold one line per case, assertNear(getOr(estimate(-400, 1), 0.0), 17190, 2000, 0.0), and shows the number when it fails.", "near5.tes"),
        w("math.polynomial(x, coefficients)", None, GEN, "library", "large", False,
          "Missing, so the port adds a function. The Python author recorded the same.", "missing.py")]),
    "solarpositioning-79c00443": (True, "500 random times and places agree with Python within 1e-7 degrees. The failure where Java gives NaN is listed.", [
        w("date: time.ZonedDateTime", "large", GEN, "library", "large", False, "std.time has no calendar fields, so the port adds a type.", "missing.py"),
        w("math.toRadians and math.toDegrees", "large", GEN, "library", "large", False, "Both are missing, so the port adds two functions.", "missing.py"),
        w("math.remainder(angle, 360.0)", "large", GEN, "library", "large", False, "Only for Int. It could be written in place in one line, but the port adds a function.", "missing.py"),
        w("assertNear in a table row", "large", GEN, "tool", "large", False,
          "Each of 22 rows checks two angles of one Result. A helper that calls assertNear is refused ('has no implementation'), so the choice is a Bool helper or three lines per row.", "near4.tes")]),
    "urnlib-106be8d1": (True, "An empty value and the fragment '#' agree with Python.", []),
    "word-wrap-e59eedf0": (True, "Adding a repeated character and one already present agrees with Python. Wrapping is left out, which is listed.", [
        w("a record field that is a function", "small", GEN, "language", "small", False, "Refused in records and in variants.", "t/fnfield.tes")]),
}

python = {
    "ConfigMe-7bf10c51": (True, "2,000 random lists of paths give the same result as the Python port.".replace("Python", "Tessera"), [
        w("prop: Property[object]", "small", NOT, "language", "small", False, "Any is the ordinary way to accept every type argument, and Python runs both forms.", "pychecks.py"),
        w("parameterized tests", "small", GEN, "tool", "small", False, "unittest has only subTest, which does not call setUp.", "pychecks.py"),
        w("assertRaises with an exact message", "small", AVO, "tool", "small", False, "assertRaisesRegex with re.escape between \\A and \\Z is exact and takes one line.", "pychecks.py")]),
    "ConfigMe-aa91a6b3": (True, "Setting a path with no lines twice reports the error and keeps the new lines.", [
        w("a mutable default value", "small", NOT, "language", "small", False, "None as default is the ordinary form.", "pychecks.py"),
        w("dict.put that returns the old value", "small", GEN, "library", "small", False, "No dict method replaces a value and returns the old one.", "pychecks.py"),
        w("IllegalStateError", "small", NOT, "library", "small", False, "RuntimeError or an own class is the ordinary form.", "pychecks.py")]),
    "EvalEx-7c39c547": (True, "2,000 random texts and columns give the same result as the Tessera port.", []),
    "JSONata4Java-1485a41c": (True, "1,500 random lists give the same order as the Tessera port.", [
        w("cmp(left_key, right_key)", "small", GEN, "library", "small", False, "There is no cmp.", "pychecks.py"),
        w("float(value) for a huge int", "large", GEN, "library", "large", True, "It raises OverflowError. Python compares int and float exactly, so only the copy of Java's doubleValue needs the helper.", "pychecks.py"),
        w("a total order on floats", "small", GEN, "library", "small", True, "Only Double.compare puts -0.0 before 0.0.", "pychecks.py"),
        w("return 'text', value", "small", GEN, "language", "small", True, "Only Java orders text by UTF-16 units.", "pychecks.py")]),
    "Leetcode-2110c6b0": (True, "An empty tree and a search that leaves the tree both give None.", []),
    "Simple-DSL-7d81cd9e": (True, "Leading, inner and trailing empty parts, an empty text and an empty separator follow the original; letters whose case pairs differ are listed.", [
        w("value.split(separator)", "large", GEN, "library", "large", True, "Only Java drops trailing empty parts and splits at an empty separator.", "pychecks.py"),
        w("single_value.strip()", "small", GEN, "library", "small", True, TRIM_P, "pychecks.py"),
        w("equals_ignore_case", "small", GEN, "library", "small", False, "No comparison ignores case. Labelled like text.lower in Tessera.", "pydiff.py"),
        w("a list without quotes in an f-string", "small", NOT, "library", "small", True, "', '.join is the ordinary form. The Tessera port does the same and did not record it.", "pychecks.py")]),
    "adr-j-7fe616c5": (True, "The same names are accepted as in the original.", [
        w("rf\"(\\d{MAX_ID_LENGTH})-\"", "small", NOT, "language", "small", False, "Doubled braces are the ordinary escape in an f-string, and r\"...%d...\" % n avoids them.", "pychecks.py")]),
    "aws-java-nio-spi-for-s3-ea1044d5": (True, "Another bucket name gives the same path '/'.", [
        w("first.strip()", "small", GEN, "library", "small", True, TRIM_P, "pychecks.py")]),
    "aws-secretsmanager-jdbc-d25e52d6": (True, "Nine combinations of missing, empty and given parts follow the original.", []),
    "cbor-java-cabd70d0": (True, "All 256 bytes agree with the Tessera port.", []),
    "common-custom-user-data-gradle-plugin-982c7798": (True, "'git@a:b@github.com/x/y' gives None, as the original should. The hosts it refuses beyond the original are listed.", [
        w("urlunsplit that refuses a bad host", "large", GEN, "library", "large", False, "It builds 'https://my github.com/a b%'.", "pychecks.py"),
        w("quote(path) that keeps letters outside ASCII", "small", GEN, "library", "small", True, "quote with safe characters escapes ü, which is valid too. Only java.net.URI keeps it.", "pychecks.py")]),
    "dataframe-ec-12af9919": (True, "Empty text, both kinds of quote and a line feed follow the original.", []),
    "dotenv-java-bbfbcfa6": (True, "2,500 random lines agree with Tessera. The line separators in a comment are listed.", [
        w("line.strip()", "small", GEN, "library", "small", True, TRIM_P, "pychecks.py"),
        w("a slice that fails outside the text", "small", GEN, "language", "small", True, "Slices never fail. The check only copies an exception that comes from a mistake in the original.", "pychecks.py")]),
    "ensembler-60ec3bf0": (True, "Joining twice, and joining after accepting, follow the original.", [
        w("parameterized tests", "small", GEN, "tool", "small", False, "unittest has only subTest, which does not call setUp.", "pychecks.py")]),
    "frigga-126b52a5": (True, "3,000 random tags, 238 of them valid, agree with Tessera.", []),
    "graphql-java-annotations-183752ce": (True, "' true', -0.0, the smallest float and -1 follow the original.", [
        w("math.isfinite(value)", "small", GEN, "library", "small", True, "It fails for a huge int. value != 0 needs no conversion; only the copy of the original's failure for NaN does.", "pychecks.py")]),
    "java-solutions-8d81307e": (True, "1,000 random lists agree with Tessera.", []),
    "jwarc-d47a479c": (False,
        "Not listed: '%41%ED%A0%80' gives '%edA%a0%80'. Java's decoder reports an encoded surrogate as one malformed part of three bytes, so the original gives '%ed%a0%80A'. Python's decoder reports it byte by byte.", [
        w("unquote_plus(text, errors=\"percentescape\")", "large", GEN, "library", "large", True,
          "No built-in handler keeps %xx, and a function is needed for the order of the original, which writes wrong bytes before the text that precedes them. In the right order, one codecs.register_error with a lambda is enough: no difference in 50,000 random inputs.", "simple.py")]),
    "markedj-2dce74e1": (True, "100,000 random texts agree with a model of the original.", [
        w("(?!\\s*$)", "small", GEN, "library", "small", True, "Only Java's $ matches before U+0085, U+2028 and U+2029.", "pychecks.py")]),
    "nbvcxz-ee8d5c62": (True, "A constant without parameters, so there is no other input.", []),
    "solarpositioning-4d35aecb": (True, "715 months from -1999 to 2999 agree with Tessera within 1e-8.", [
        w("date(-400, 1, 1)", "large", GEN, "library", "large", False, "date begins at year 1, so the port adds a type.", "pychecks.py"),
        w("math.polynomial(coefficients, x)", "large", GEN, "library", "large", False, "Missing, so the port adds a function.", "pychecks.py")]),
    "solarpositioning-79c00443": (True, "500 random times and places agree with Tessera within 1e-7 degrees.", [
        w("asin and sqrt that give NaN", "large", GEN, "library", "large", True, "They raise ValueError. Only the copy of Java's NaN needs the helper; a new program would write min(1.0, s).", "pychecks.py"),
        w("date: AwareDatetime", "small", GEN, "library", "small", False, "One type covers datetimes with and without a zone.", "pychecks.py")]),
    "urnlib-106be8d1": (True, "An empty value and the fragment '#' follow the original.", [
        w("a frozen, hashable dict", "large", GEN, "library", "large", False, "There is none, so the port adds __hash__ and copies in __post_init__.", "pychecks.py"),
        w("assignment in __post_init__ of a frozen dataclass", "small", GEN, "language", "small", False, "It is refused; object.__setattr__ is the only way.", "pychecks.py"),
        w("NULL = RQF_RFC8141(...) inside the class", "small", GEN, "language", "small", False, "The class has no name yet in its own body.", "pychecks.py")]),
    "word-wrap-e59eedf0": (True, "100,000 random texts and settings agree with a model of the original.", [
        w("def from(text)", "small", GEN, "language", "small", False, "from is a keyword.", "pychecks.py"),
        w("strip and isspace that keep no-break spaces", "large", GEN, "library", "large", False, "They count U+00A0 as white space, where a wrapper must not break. The list of characters takes 6 lines.", "pychecks.py")]),
}

same = "Both cover the function and the helpers it needs."
pairs = {id: (True, None, same, []) for id in tessera}
pairs.update({
    "aws-java-nio-spi-for-s3-ea1044d5": (False, "python", "Python also ports how a path is built and trimmed; Tessera writes '/' directly.", ["first.strip()"]),
    "ensembler-60ec3bf0": (False, "python", "Python also ports accepting, declining, the member limit and the state.", ["parameterized tests"]),
    "word-wrap-e59eedf0": (False, "python", "Python ports the whole wrapping algorithm; Tessera only the builder and its set of characters.", ["strip and isspace that keep no-break spaces"]),
    "urnlib-106be8d1": (False, "python", "Python ports the whole class: checks, copies, hash and NULL. Tessera ports only the text.", ["a frozen, hashable dict", "assignment in __post_init__ of a frozen dataclass", "NULL = RQF_RFC8141(...) inside the class"]),
    "dotenv-java-bbfbcfa6": (False, "python", "Python also ports the reader and the option for a missing file. Both workarounds are in the shared part.", []),
    "adr-j-7fe616c5": (False, "python", "Python reads the directory; Tessera takes the names.", []),
    "Leetcode-2110c6b0": (False, "python", "Python also ports the builder of trees that the tests use.", []),
    "ConfigMe-aa91a6b3": (False, "python", "Python also ports the constructor that takes a map, and getAllComments.", ["a mutable default value"]),
    "solarpositioning-79c00443": (False, "python", "Python converts from any time zone and makes pressure and temperature optional; Tessera takes UTC fields.", ["date: AwareDatetime"]),
})

skips = {
    "a": [("event-ruler-68481127", "library", "The change reads tokens and positions from a Jackson parser."),
          ("chesslib-cf68677e", "size", "loadNextGame with addProperty is over 150 lines."),
          ("cucumber-reporting-f11e9867", "effects", "It writes to a shared Velocity context."),
          ("reasonml-idea-plugin-f665f0fc", "library", "It drives the PSI builder of IntelliJ."),
          ("reasonml-idea-plugin-69749af0", "library", "It drives the PSI builder of IntelliJ."),
          ("reasonml-idea-plugin-11d991db", "library", "It needs the PSI elements of IntelliJ."),
          ("Simple-DSL-81182e58", "size", "consume has about 65 lines and needs about 90 lines of helpers.")],
    "b": [("assertj-vavr-f4d7f276", "library", "It only stores comparison objects of AssertJ."),
          ("aws-java-nio-spi-for-s3-8ae86f85", "size", "toUri needs about 170 lines of path code."),
          ("whatsapp-business-java-api-362caf5e", "library", "The fix is a Jackson annotation."),
          ("whatsapp-business-java-api-fd321cb6", "library", "The fix is a constructor that only Jackson calls."),
          ("cloudsimplus-61c8b942", "effects", "The constructor reads mutable static defaults and sets up a mutable host."),
          ("openapi-to-plantuml-77334086", "size", "toPlantUml with toPlantUmlInner alone is well over 80 lines."),
          ("jwarc-e00ce46c", "size", "encode with its helpers is about 140 lines and reads JSON tokens."),
          ("jwarc-62dffb16", "size", "A generated state machine of several hundred lines."),
          ("jwarc-6c7083b7", "size", "The same generated parser."),
          ("ByteSkript-1dce2997", "effects", "It prints while compiling."),
          ("ari-proxy-610e9b67", "effects", "It sends a message to an actor. Judged from the patch only."),
          ("salespoint-85a764f8", "effects", "It uses a database and the clock.")],
    "c": [("lsp4intellij-8b03edde", "effects", "File.toURI reads the current directory and the file system."),
          ("rcv-688920f2", "effects", "Every changed function writes files or changes their permissions."),
          ("rcv-c80e6272", "size", "generateSummarySpreadsheet is about 180 lines."),
          ("rcv-076f75e2", "size", "identifyWinners is about 100 lines and needs the tiebreak class."),
          ("crawler-commons-2c2cb3bf", "size", "parseContent is about 150 lines without its handlers.")],
    "d": [("beanshell-7a60a06b", "size", "The changed methods need the namespaces and the interpreter."),
          ("beanshell-f345606a", "language", "The fix decides whether two equal strings are the same object. A Tessera value has no identity, so no port can show it; attempt.tes fails for that reason."),
          ("crowdin-api-client-java-f0f22b2b", "library", "The fix is a date format given to Jackson."),
          ("jaxb-xew-plugin-f4893513", "library", "It changes the code model of XJC in place."),
          ("jansi-58260c6c", "size", "AnsiRenderer alone has 152 lines of code.")],
}


def ports(side, language):
    return [{"id": id, "language": language, "faithful": f, "notes": n, "workarounds": ws} for id, (f, n, ws) in sorted(side.items())]


review = {
    "skips": [{"id": i, "author": a, "label": label, "why": why} for a, rows in skips.items() for i, label, why in rows],
    "ports": ports(tessera, "tessera") + ports(python, "python"),
    "pairs": [{"id": i, "same_scope": s, "larger": larger, "why": why, "workarounds_from_extra_scope": x} for i, (s, larger, why, x) in sorted(pairs.items())],
}

if __name__ == "__main__":
    (B / "review/review.json").write_text(json.dumps(review, ensure_ascii=False, indent=2) + "\n")
    folders = {p.name for p in (B / "ports").iterdir() if (p / "port.tes").exists()}
    assert folders == set(tessera) == set(python) == {p.name for p in (B / "python").iterdir() if p.is_dir()}
    print("skips", collections.Counter(s["label"] for s in review["skips"]), len(review["skips"]))
    extra = {(i, x) for i, p in pairs.items() for x in p[3]}
    for name, side in (("tessera", tessera), ("python", python)):
        rows = [(i, x) for i, (_, _, ws) in side.items() for x in ws]
        for i, x in rows:
            assert (B / x["evidence"]).exists(), x
        recorded = sum(len(json.loads((B / ("ports" if name == "tessera" else "python") / i / "meta.json").read_text())["workarounds"]) for i in side)
        print("\n##", name, "all", len(rows), "recorded", sum(x["recorded"] for _, x in rows), "in meta", recorded)
        for i in side:
            m = len(json.loads((B / ("ports" if name == "tessera" else "python") / i / "meta.json").read_text())["workarounds"])
            assert m == sum(x["recorded"] for x in side[i][2]), i
        print(collections.Counter((x["verdict"], x["cost"]) for _, x in rows))
        print("kinds of genuine", collections.Counter((x["kind"], x["cost"]) for _, x in rows if x["verdict"] == GEN))
        print("genuine java_only", collections.Counter(x["cost"] for _, x in rows if x["verdict"] == GEN and x["java_only"]))
        big = [(i, x) for i, x in rows if x["verdict"] == GEN and x["cost"] == "large"]
        a = sorted({i for i, _ in big})
        b = sorted({i for i, x in big if not x["java_only"]})
        c = sorted({i for i, x in big if not x["java_only"] and (i, x["wanted"]) not in extra})
        for label, ids in (("large", a), ("not java_only", b), ("not extra", c)):
            print(label, len(ids), ids)
        print("unfaithful", [i for i, v in side.items() if not v[0]])
        for i, x in rows:
            if not x["recorded"] or x["verdict"] != GEN or x["cost"] != x["author_cost"]:
                print("  changed:", i, "|", x["wanted"], "|", x["author_cost"], "->", x["verdict"], x["cost"])
    for i, x in extra:
        assert x in [y["wanted"] for y in python[i][2]], x
    print("larger scope", [i for i, p in pairs.items() if not p[0]])

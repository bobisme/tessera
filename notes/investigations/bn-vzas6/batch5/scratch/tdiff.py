"""Compare the Tessera ports with the models, through copies that have a main."""
import base64
import json
import random
import subprocess

from models import B, br, percent_plus_decode

r = random.Random(2)
SCRATCH = B / "review/scratch"


def run(name, source, main, args):
    path = SCRATCH / f"run_{name}.tes"
    path.write_text(source + "\n\n" + main + "\n")
    done = subprocess.run(
        [str(B / "bin/tessera"), "run", str(path), "--only", "mainX", "-"],
        input=json.dumps(args), capture_output=True, text=True,
    )
    print(name, "=>", (done.stdout.strip() or "ERR " + done.stderr.strip())[:1500])


def source(id):
    return (B / "ports" / id / "port.tes").read_text()


def differ(call, kind="Seq String"):
    return (
        f"mainX(xs: {kind}, want: Seq String) → Seq (Int, String, String) ← "
        f"filter(((_, a, b)) ↦ a ≠ b, map(((i, x)) ↦ (i, {call}, want[i]), seq.enumerate(xs)))"
    )


PIECES = "%41 %FF %E2 %98 %83 %ED %A0 %80 %F0 %90 %C3 a + %z %4 %F4 %E0 %C0".split()
words = ["".join(r.choice(PIECES) for _ in range(r.randint(0, 7))) for _ in range(1500)]
jwarc = source("jwarc-d47a479c")
run("jwarc_decode", jwarc, differ("percentPlusDecode(x)"), [words, [percent_plus_decode(w) for w in words]])
blobs = [[r.randrange(256) for _ in range(n)] for n in range(40)]
run("jwarc_base64", jwarc, differ("base64(x)", "Seq Bytes"),
    [blobs, [base64.b64encode(bytes(b)).decode() for b in blobs]])

cases = []
for _ in range(3000):
    t = "".join(r.choice(" \\\n\r\u2028\x85a\u00a0\x1c") for _ in range(r.randint(0, 7)))
    cases.append((r.choice(["  \n", "\\\n"]) if r.random() < 0.7 else "") + t)
wanted = ["|".join(br(t)) for t in cases]
uses = "use std.seq as seq\nuse std.text as text\n"
run("markedj_port", uses + source("markedj-2dce74e1"), differ('text.joinWith("|", br(x))'), [cases, wanted])
run("markedj_one_pattern", uses + (SCRATCH / "br_exact.tes").read_text(), differ('text.joinWith("|", br(x))'), [cases, wanted])

urls = (SCRATCH / "urls.txt").read_text().split("\n")
run("gradle", source("common-custom-user-data-gradle-plugin-982c7798"),
    "mainX(xs: Seq String) → Seq (Option String) ← map(toWebRepoUri, xs)", [urls])

dsl = source("Simple-DSL-7d81cd9e")
run("dsl_split", dsl,
    'mainX(xs: Seq String) → Seq (Result (Seq String) String) ← map(x ↦ addValue(multiple("n", ","), x, []), xs)',
    [[",a,,b,,", ",", "", " a , \u00a0b"]])
run("dsl_case", dsl,
    'mainX(xs: Seq (String, String)) → Seq (Result (Seq String) String) ← map(((a, b)) ↦ addValue(⟨single("n") ∥ allowedValues: Some([a])⟩, b, []), xs)',
    [[list(p) for p in ["\u212ak", "\u017fs", "\u00df\u1e9e", "\u0131i", "\u0130i", "\u03a3\u03c2", "\u01c5\u01c6"]]])
run("evalex", source("EvalEx-7c39c547"),
    "mainX(xs: Seq (String, Int)) → Seq (Result Token ParseException) ← map(((s, c)) ↦ parseNumberLiteral(s, c), xs)",
    [[["e.1", 2], ["1..2", 1], ["1e+5e2", 1], ["1ee", 1], ["1.e5+1", 1], ["0X", 1], ["1+2", 1]]])
run("configme", source("ConfigMe-7bf10c51"),
    "mainX(xs: Seq (Seq String)) → Seq (Result (Seq String) String) ← map(createdPaths, xs)",
    [[["a.b", "a"], ["a", "a..b"], ["", ".a"], ["a", "a."]]])
run("adr", source("adr-j-7fe616c5"), "mainX(xs: Seq String) → Int ← highestIndex(xs)",
    [["0007-", "0009", "00012-x", "123-4x", "9998-a-b", "x0001-"]])
run("frigga", source("frigga-126b52a5"), "mainX(xs: Seq String) → Seq (Option AppVersion) ← map(parseName, xs)",
    [["a-1-2.h", "a-1-h", "a-1-hx.y/j/1", "a-b-1-2", "a-1-2/j/x"]])
run("dotenv", source("dotenv-java-bbfbcfa6"),
    "mainX(xs: Seq String) → Seq (Result (Seq DotenvEntry) String) ← map(x ↦ parse([x], true), xs)",
    [["a=b # c\u2028d", 'a="b" # c', " \u0001a = 'x#y' # z", "=x"]])

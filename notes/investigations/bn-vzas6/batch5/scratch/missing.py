"""Each name that a Tessera author missed, imported alone: which are really missing?"""
import subprocess

from models import B

T = str(B / "bin/tessera")
S = B / "review/scratch"
for module, name in [
    ("seq", "dropLastWhile"), ("text", "trimWhere"), ("text", "equalIgnoringCase"), ("bytes", "toBase64"),
    ("time", "Date"), ("time", "ZonedDateTime"), ("math", "toRadians"), ("math", "toDegrees"),
    ("math", "polynomial"), ("math", "compare"), ("json", "field"), ("url", "encodePath"), ("seq", "sortWith"),
]:
    p = S / "missing_one.tes"
    p.write_text(f"use std.{module} ({name})\n\ntest \"x\"\n  assert true\n")
    d = subprocess.run([T, "test", str(p)], capture_output=True, text=True)
    print(module, name, "->", (d.stdout + d.stderr).strip().split("\n")[-1][-110:])

SAMPLES = {
    "remainder of Real": 'use std.math as math\nf(x: Real) → Real ← math.remainder(x, 360.0)\ntest "x"\n  assert f(370.0) = 10.0\n',
    "modulo of Real": 'use std.math as math\nf(x: Real) → Real ← math.modulo(x, 360.0)\ntest "x"\n  assert f(370.0) = 10.0\n',
    "remainder in one line": 'use std.math as math\nf(x: Real) → Real ← x - 360 × math.floor(x ÷ 360)\ntest "x"\n  assert f(370.0) = 10.0\n',
    "sum of powers": 'f(x: Real) → Real ← 120 - 0.98 × x + 2 × x^2\ntest "x"\n  assert f(1.0) > 0\n',
    "std polynomial by dot": 'f(x: Real) → Real ← 120 - 0.98 × x + 2 × x²\ntest "x"\n  assert f(1.0) > 0\n',
    "encode by parts": 'use std.url as url\nuse std.text as text\nf(p: String) → String ← text.joinWith("/", map(url.encode, text.splitOn(p, "/")))\ntest f\n  "/a b/c%" ⇒ "/a%20b/c%25"\n',
    "trim is Unicode": 'use std.text as text\ntest "x"\n  assert text.trim("\\u{a0}a\\u{1}") = "a\\u{1}"\n',
}
for label, code in SAMPLES.items():
    p = S / "missing_one.tes"
    p.write_text(code)
    d = subprocess.run([T, "test", str(p)], capture_output=True, text=True)
    print(label, "->", " / ".join((d.stdout + d.stderr).strip().split("\n"))[:260])

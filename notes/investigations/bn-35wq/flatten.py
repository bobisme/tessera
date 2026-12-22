"""Write each trial module as one file, without tests, from the repository."""
import pathlib
import re

ROOT = pathlib.Path(__file__).resolve().parents[3]
OUT = pathlib.Path(__file__).parent / "modules"
TSTAT = ROOT / "examples/packages/tstat/src"
STD = ROOT / "stdlib/1"


def body(path):
    """The definitions of a module, private and without tests."""
    text = path.read_text()
    text = re.split(r"\n(?=test |property )", text)[0]
    text = text.replace("\npub opaque type", "\ntype").replace("\npub type", "\ntype")
    text = re.sub(r"^(pub )?use .*\n", "", text, flags=re.M)
    return re.sub(r"^pub ", "", text, flags=re.M).strip() + "\n"


def types(path, *names):
    lines = path.read_text().splitlines()
    found = [re.sub(r"^pub ", "", l) for l in lines if re.match(r"(pub )?type (%s) " % "|".join(names), l)]
    assert len(found) == len(names), (path, names)
    return "\n".join(found) + "\n"


MODULES = {
    "seq": ("use std.seq as base\n", body(STD / "seq.tes").replace("concatSeq(parts)", "base.concat(parts)")),
    "report": ("use std.text as text\n", types(TSTAT / "summary.tes", "Summary", "Change") + body(TSTAT / "report.tes")),
    "arguments": ("use std.seq as seq\n", body(TSTAT / "arguments.tes")),
    "summary": (
        "use std.collections as collections\nuse std.stats as stats\n",
        types(TSTAT / "measurements.tes", "Measurement") + body(TSTAT / "summary.tes"),
    ),
    "csv": ("use std.bytes as bytes\nuse std.seq as seq\nuse std.text as text\n", body(STD / "csv.tes")),
    "text": (None, None),
    "stats": ("use std.array as array\nuse std.math as math\n", body(STD / "stats.tes")),
}
# text.tes: Unicode primitives are only available inside std, so leave out the
# definitions that use them.
blocks = body(STD / "text.tes").split("\n\n")
kept = [b for b in blocks if "unicode" not in b and "WordLimit" not in b]
kept = "\n\n".join(kept).replace("ByteSpan", "bytes.Span").replace("BytesError", "bytes.Error")
kept = kept.replace("toRunes(text)", "base.toRunes(text)").replace("realFromDecimal(text)", "toOption(base.parseReal(text))")
kept += """

split(text, separator) : String × String → Result (Seq String) Error ←
  match base.split(text, separator)
    Ok(parts) → Ok(parts)
    Err(_) → Err(EmptyNeedle)

toOption(found) : Result Real base.NumberError → Option Real ←
  match found
    Ok(value) → Some(value)
    Err(_) → None()
"""
MODULES["text"] = ("use std.bytes as bytes\nuse std.text as base\n", kept.strip() + "\n")

OUT.mkdir(exist_ok=True)
for name, (imports, text) in MODULES.items():
    (OUT / f"{name}.tes").write_text(imports + "\n" + text)

#!/usr/bin/env -S uv run --python 3.12
# /// script
# requires-python = ">=3.12"
# dependencies = ["tiktoken", "tokenizers"]
# ///
"""What does a glyph cost a language model? Measured with real tokenizers.

Claims under test (notes/brainstorm.md, "A model-facing interface" and "What a glyph costs"):

1. "Glyph count is a poor proxy for model cost": count the tokens each
   candidate glyph costs under production tokenizers.
2. For the eight Uiua solutions next door, compare four encodings of the same
   programs: glyphs as written, glyphs replaced by their English names (taken
   from `uiua doc`, checked by formatting the result back to glyphs), one
   dedicated token per glyph, and the Python references.
3. Compressed size as a tokenizer-independent measure of how much there is to say.
4. How much of each Uiua solution is spent turning text into arrays.
5. Which glyph sequences repeat often enough to want a name.

Nothing here runs Tessera, and no model is queried. Token counts are properties
of the tokenizers. Programs are read, never printed, apart from short glyph n-grams.

Run:  uv run --python 3.12 verification/07_tokens.py
"""

from __future__ import annotations

import ast
import os
import re
import shutil
import subprocess
import tempfile
import zlib
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
AOC = Path(os.environ.get("AOC_DIR", HERE / "../../aoc/2026")).resolve()
UIUA = Path(os.environ.get("AOC_UIUA_DIR", HERE / "../../aoc-uiua/2026")).resolve()
DAYS = range(1, 9)

# ------------------------------------------------------------ tokenizers


def load_tokenizers():
    import tiktoken

    out = {}
    for name in ("o200k_base", "cl100k_base"):
        enc = tiktoken.get_encoding(name)
        out[name] = lambda s, enc=enc: len(enc.encode(s))
    try:
        from tokenizers import Tokenizer

        for label, repo in (("deepseek-coder (32k BPE)", "deepseek-ai/deepseek-coder-1.3b-base"),):
            tok = Tokenizer.from_pretrained(repo)
            tok = tok.compile() if hasattr(tok, "compile") else tok  # tokenizers >= 1.0 encodes through a compiled tokenizer
            out[label] = lambda s, tok=tok: len(tok.encode(s, add_special_tokens=False).ids)
    except Exception as exc:  # offline or the repository moved: the two encodings above still run
        print(f"(skipping the open-model tokenizer: {type(exc).__name__})")
    return out


# ------------------------------------------------------------ sources

VOCABULARY = {  # the brainstorm's candidate table, with the names its text uses
    "+": "add", "−": "subtract", "×": "multiply", "÷": "divide", "↧": "minimum", "↥": "maximum",
    "∑": "sum", "∏": "product", "/": "reduce", "\\": "scan",
    "⧻": "length", "△": "shape", "↯": "reshape", "⍉": "transpose", "⇌": "reverse",
    "⇡": "range", "↑": "take", "↓": "drop", "⊏": "gather", "⊚": "where",
    "◴": "unique", "⊛": "classify", "⊕": "group", "⍏": "ascending", "⍖": "descending",
    "≡": "map", "⊞": "outer", "⧈": "windows",
    "⟨": "fork", "∥": "branch", "⟩": "end", "⍥": "repeat", "μ": "fixpoint",
    "°": "inverse", "⍜": "under", "∂": "derivative",
    "←": "define", "→": "then", "·": "input", "≡ ": "equivalent",
}  # fmt: skip

DAY1_VIEWS = {
    "pipeline": """solve(xs) ←
  counts ← frequencies xs
  ⟨ most:  counts → keysByCount(desc) → take 3 → product
    least: counts → keysByCount(asc)  → take 3 → product ⟩""",
    "glyphs": "solve ← ⟨most: ∏ ↑3 ⍖ ∥ least: ∏ ↑3 ⍏⟩ ⊕⧻",
    "graph listing": """%0 = input                               : Int[n]
%1 = frequencies %0                       : OrderedMap[Int, Nat, k]
%2 = keys_by_value %1 descending stable   : Int[k]
%3 = keys_by_value %1 ascending  stable   : Int[k]
%4 = take 3 %2                           : Int[3]  requires k ≥ 3
%5 = take 3 %3                           : Int[3]  requires k ≥ 3
%6 = product %4                          : Int
%7 = product %5                          : Int
%8 = record most:%6 least:%7""",
}


def uiua_core(day: int) -> str:
    """Bindings only: no comments, no test block, no line that reads the input file."""
    lines, in_test = [], False
    for line in (UIUA / f"2026-{day:02d}.ua").read_text().splitlines():
        s = line.strip()
        if s.startswith("┌─╴"):
            in_test = True
        if not in_test and s and not s.startswith("#") and "&fras" not in s:
            lines.append(line.rstrip())
        if s.startswith("└─╴"):
            in_test = False
    return "\n".join(lines) + "\n"


def python_core(day: int) -> str:
    """Functions, classes and constants of the solution, re-printed without comments."""
    tree = ast.parse((AOC / f"2026-{day:02d}.py").read_text())
    keep = []
    for node in tree.body:
        if isinstance(node, (ast.Import, ast.ImportFrom, ast.If, ast.Expr)):
            continue
        if isinstance(node, (ast.FunctionDef, ast.ClassDef)):
            if node.name in {"_test", "run"} or node.name.endswith("_old"):
                continue
        targets = getattr(node, "targets", None) or [getattr(node, "target", None)]
        names = {getattr(t, "id", "") for t in targets if t is not None}
        if any(n.startswith("CONTROL") or n == "Input" for n in names):
            continue
        keep.append(node)
    return ast.unparse(ast.Module(body=keep, type_ignores=[])) + "\n"


# ------------------------------------------------------------ Uiua lexing and the named view

LEX = re.compile(
    r"""(?P<str>\$?"(?:\\.|[^"\\])*") | (?P<chr>@(?:\\.|.)) | (?P<num>\d+(?:\.\d+)?(?:e¯?\d+)?)
      | (?P<id>[A-Za-z][A-Za-z0-9]*) | (?P<ws>\s+) | (?P<sym>.)""",
    re.X | re.S,
)
SUBSCRIPT = dict(zip("₀₁₂₃₄₅₆₇₈₉", "0123456789"))
TYPED = {"≠": "ne", "≤": "le", "≥": "ge", "⌵": "abs"}  # multi-word names, as the formatter accepts them


def lex(text: str):
    return [(m.lastgroup or "", m.group()) for m in LEX.finditer(text)]


def glyph_names(glyphs: set[str]) -> dict[str, str]:
    """Ask the installed Uiua for the English name of each glyph."""
    names = {}
    for g in sorted(glyphs):
        out = subprocess.run(["uiua", "doc", g], capture_output=True, text=True).stdout
        first = next((line for line in out.splitlines() if line.strip()), "")
        if first.startswith(g + " "):
            names[g] = TYPED.get(g) or first[len(g) + 1 :].strip()
    return names


def named_view(text: str, names: dict[str, str]) -> str:
    out = []
    for kind, tok in lex(text):
        if kind == "sym" and tok == "←":
            out.append(" = ")
        elif kind == "sym" and tok == "¯":
            out.append("`")
        elif kind == "sym" and tok in SUBSCRIPT:
            out.append("__" + SUBSCRIPT[tok])
        elif kind == "sym" and tok in names:
            out.append(" " + names[tok] + " ")
        elif kind == "num":
            out.append(tok.replace("¯", "`"))
        elif kind == "sym" and tok == "_":  # a strand such as ∞_2 allows no spaces around the underscore
            out[-1] = out[-1].rstrip(" ")
            out.append("_\0")
        else:
            out.append(tok)
    text = re.sub("\0 ?", "", "".join(out))
    text = re.sub(r" (__\d)", r"\1", text)  # a subscript binds to the name before it
    return "\n".join(re.sub(r"(?<=\S) {2,}", " ", line).rstrip() for line in text.splitlines()) + "\n"


def formats_back(named: str, original: str) -> bool:
    """Does the real formatter turn the named view back into the glyph source?"""
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "roundtrip.ua"
        path.write_text(named)
        run = subprocess.run(["uiua", "fmt", str(path)], capture_output=True, text=True)
        if run.returncode != 0:
            return False
        squash = lambda s: re.sub(r"\s+", "", s)
        return squash(path.read_text()) == squash(original)


def dedicated(text: str, count) -> int:
    """Tokens if every non-ASCII glyph had its own vocabulary entry."""
    glyphs = sum(1 for ch in text if ord(ch) > 127)
    return glyphs + sum(count(run) for run in re.findall(r"[\x00-\x7f]+", text) if run.strip())


# Hand classification, by reading the eight files: which lines only turn text into arrays.
PARSING = {
    1: ["Indices ←", "Numbers ← (", "⊂@\\n ⨬", "⊸(⊚=@\\n)", "°(⊥10) ⍉ ↥0-@0"],
    2: [],
    3: ["Parse ←"],
    4: ["Indices ←", "Bars ← (", "⨬(∘|˜⊂@\\n)", "↥@? ⊏ Indices"],
    5: ["Kind    ←", "⊜(□↘¯1↘1)⊸≠@\\s"],
    6: ["Edges ←", "Graph ← (", "↯∞_2 ⬚0⊜Edges", "⊂⟜(≡⇌) ▽⊸(≠0⊢⍉)", "⬚0⊕∘⊃(⊢⍉)(⊣⍉)"],
    7: ["Names   ←", "Coords  ←"],
    8: ["°⊟₃ ⊜(⊣⊜□⊸≠@\\s)⊸≠@\\n", "°□ ⊙(Positions ∩(⋕°□))"],
}


def parsing_lines(day: int, core: str) -> tuple[str, int]:
    picked, found = [], 0
    for prefix in PARSING[day]:
        hits = [line for line in core.splitlines() if line.strip().startswith(prefix)]
        found += bool(hits)
        picked += hits[:1]
    return "\n".join(picked) + ("\n" if picked else ""), len(PARSING[day]) - found


# ------------------------------------------------------------ report


def deflate(text: str) -> int:
    comp = zlib.compressobj(9, zlib.DEFLATED, -15)
    return len(comp.compress(text.encode()) + comp.flush())


def main():
    toks = load_tokenizers()
    names = list(toks)

    print("1. Tokens per candidate glyph, alone (the brainstorm's vocabulary table)")
    glyphs = [g.strip() for g in VOCABULARY]
    for name, count in toks.items():
        hist = Counter(count(g) for g in glyphs)
        word = Counter(count(" " + w) for w in VOCABULARY.values())
        mean = sum(k * v for k, v in hist.items()) / len(glyphs)
        wmean = sum(k * v for k, v in word.items()) / len(glyphs)
        spread = ", ".join(f"{v} cost {k}" for k, v in sorted(hist.items()))
        print(f"   {name:<26} {len(glyphs)} glyphs: {spread}; mean {mean:.2f}.  English names: mean {wmean:.2f}")
    costly = sorted(glyphs, key=lambda g: -toks["o200k_base"](g))[:10]
    print("   most expensive under o200k_base:", "  ".join(f"{g}={toks['o200k_base'](g)}" for g in costly))

    print("\n2. The three day 1 views from the brainstorm")
    print(f"   {'view':<16}{'chars':>7}{'bytes':>7}" + "".join(f"{n.split(' ')[0]:>16}" for n in names))
    for view, text in DAY1_VIEWS.items():
        row = "".join(f"{toks[n](text):>16}" for n in names)
        print(f"   {view:<16}{len(text):>7}{len(text.encode()):>7}{row}")

    if not UIUA.is_dir() or not AOC.is_dir():
        print(f"\n(no puzzle directories at {UIUA} and {AOC}; skipping the corpus measurements)")
        return
    ucore = {d: uiua_core(d) for d in DAYS}
    pcore = {d: python_core(d) for d in DAYS}
    have_uiua = shutil.which("uiua") is not None
    used = {tok for d in DAYS for kind, tok in lex(ucore[d]) if kind == "sym" and ord(tok) > 127}
    table = glyph_names(used) if have_uiua else {}
    named = {d: named_view(ucore[d], table) for d in DAYS}

    print("\n3. Days 1-8: the same Uiua programs in three encodings, and the Python references")
    if have_uiua:
        ok = sum(formats_back(named[d], ucore[d]) for d in DAYS)
        print(f"   named view formats back to the glyph source with `uiua fmt`: {ok} of {len(DAYS)} files")
        print(f"   distinct non-ASCII glyphs in use: {len(used)}, of which {len(table)} are named by `uiua doc`")
    for name, count in toks.items():
        g = sum(count(ucore[d]) for d in DAYS)
        n = sum(count(named[d]) for d in DAYS)
        one = sum(dedicated(ucore[d], count) for d in DAYS)
        p = sum(count(pcore[d]) for d in DAYS)
        print(f"   {name:<26} glyphs {g:>6,}   names {n:>6,} ({n / g:.2f}x)   one token per glyph {one:>6,} ({one / g:.2f}x)   Python {p:>6,} ({p / g:.2f}x)")
    count = toks["o200k_base"]
    print(f"   {'day':<5}{'Uiua chars':>11}{'glyph tok':>11}{'named tok':>11}{'Python chars':>14}{'Python tok':>12}   (o200k_base)")
    for d in DAYS:
        print(f"   {d:<5}{len(ucore[d]):>11,}{count(ucore[d]):>11,}{count(named[d]):>11,}{len(pcore[d]):>14,}{count(pcore[d]):>12,}")
    chars = sum(len(ucore[d]) for d in DAYS)
    nonascii = sum(1 for d in DAYS for ch in ucore[d] if ord(ch) > 127)
    print(f"   Uiua: {chars:,} characters, {nonascii:,} of them non-ASCII glyphs; {sum(count(ucore[d]) for d in DAYS) / chars:.2f} tokens per character")
    print(f"   Python: {sum(len(pcore[d]) for d in DAYS):,} characters; {sum(count(pcore[d]) for d in DAYS) / sum(len(pcore[d]) for d in DAYS):.2f} tokens per character")

    print("\n4. Compressed size of all eight solutions together (raw DEFLATE, level 9)")
    for label, texts in (("Uiua, glyphs", ucore), ("Uiua, names", named), ("Python", pcore)):
        blob = "".join(texts[d] for d in DAYS)
        print(f"   {label:<14}{len(blob.encode()):>8,} bytes -> {deflate(blob):>6,}")

    print("\n5. Share of each Uiua solution that only turns text into arrays (hand-classified lines)")
    total_p = total = 0
    for d in DAYS:
        text, missing = parsing_lines(d, ucore[d])
        a, b = count(text) if text else 0, count(ucore[d])
        total_p, total = total_p + a, total + b
        stale = f"   ({missing} classified lines not found; the file changed)" if missing else ""
        print(f"   day {d}: {a:>4} of {b:>4} tokens ({a / b:5.1%}){stale}")
    print(f"   all eight: {total_p:,} of {total:,} tokens ({total_p / total:.1%})")

    print("\n6. Repeated glyph sequences (candidates for a name of their own)")
    seqs = []
    for d in DAYS:
        for line in ucore[d].splitlines():
            body = line.split("←", 1)[-1]
            seqs.append([tok if kind in ("sym", "chr") else {"id": "ɴ", "num": "#", "str": "ˢ"}[kind] for kind, tok in lex(body) if kind != "ws"])
    for n in (2, 3, 4):
        grams = Counter(tuple(s[i : i + n]) for s in seqs for i in range(len(s) - n + 1))
        grams = Counter({g: c for g, c in grams.items() if not set(g) & set("()|ɴ#ˢ[]{}")})
        top = "   ".join(f"{''.join(g)} ×{c}" for g, c in grams.most_common(8))
        print(f"   length {n}: {top}")
    singles = Counter(tok for s in seqs for tok in s if len(tok) == 1 and ord(tok) > 127 and tok not in "ɴˢ")
    covered, k = 0, 0
    for _, c in singles.most_common():
        covered, k = covered + c, k + 1
        if covered >= 0.5 * sum(singles.values()):
            break
    print(f"   {len(singles)} distinct glyphs, {sum(singles.values()):,} uses; the {k} most common account for half")


if __name__ == "__main__":
    main()

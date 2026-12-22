"""Lean text for a fold whose elements are a record of facts."""

import re

from reader import FALSE  # noqa: F401  (sets the import path)
import lean


def module(name, fold, m, found, effect):
    text = lean.module(name, fold, m, found, effect)
    fields = "\n".join(f"  {lean.ident(n[2:])} : {k}" for n, k in fold.facts.items())
    element = f"/-- What the fold uses from one element. -/\nstructure X where\n{fields}\nderiving Inhabited\n\n"
    element += "/-- Starting values that are not literals. Nothing is known about them. -/\nopaque seed : X\n\n"
    text = text.replace("@[ext] structure Source where", element + "@[ext] structure Source where", 1)
    for a, b in {
        "(x : Int)": "(x : X)", "List Int": "List X", "Option P → Int →": "Option P → X →",
        "first 0": "first default", "valid_first 0": "valid_first default",
        "def answer (s : S) : Int": "def answer (s : S) : Source",
        "def source (xs : List X) : Int": "def source (xs : List X) : Source",
    }.items():
        text = text.replace(a, b)
    text = re.sub(r"def sourceAnswer \(s : Source\) : Int :=\n.*\n", "def sourceAnswer (s : Source) : Source := s\n", text)

    def start(match):
        return match.group(0).replace("x.", "seed.")

    return re.sub(r"def (sourceStart : Source|start : S) :=\n(.+\n)+", start, text)

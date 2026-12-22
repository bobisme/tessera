"""Write tests/fixtures/csv.json: inputs, with the rows Python's csv module reads.

Usage: python tests/fixtures/csv.py tests/fixtures/csv.json
"""
import csv, io, json, random, re, sys

random.seed(20261221)
RAW = ["a", "b", ",", ",", '"', '"', "\n", "\n", "\r\n", "é", "😀", " "]
FIELD = ["x", "1", ",", '"', "\n", "\r\n", "é", "😀", " "]


def raw():
    return "".join(random.choice(RAW) for _ in range(random.randint(1, 14)))


def written():
    width = random.randint(1, 4)
    out = io.StringIO()
    writer = csv.writer(
        out,
        quoting=random.choice([csv.QUOTE_MINIMAL, csv.QUOTE_ALL]),
        lineterminator=random.choice(["\n", "\r\n"]),
    )
    writer.writerow([f"h{i}" for i in range(width)])
    for _ in range(random.randint(0, 4)):
        writer.writerow(["".join(random.choices(FIELD, k=random.randint(0, 5))) for _ in range(width)])
    text = out.getvalue()
    return text[:-1] if random.random() < 0.2 and not text.endswith("\r\n") else text


# RFC 4180, with LF allowed as a line end. Unlike Python, a quote may appear
# only in a quoted field.
ENTRY = r'(?:"(?:[^"]|"")*"|[^",\n]*)'
LINE = rf"{ENTRY}(?:,{ENTRY})*"
FILE = re.compile(rf"{LINE}(?:\r?\n{LINE})*\Z")


def rows(text):
    """The data rows, or None if the input is malformed."""
    if not FILE.match(text):
        return None
    found = [row or [""] for row in csv.reader(io.StringIO(text, newline=""), strict=True)]
    header = found[0]
    if len(set(header)) != len(header) or any(len(row) != len(header) for row in found):
        return None
    return found[1:]


texts = sorted({make() for _ in range(200) for make in (raw, written)})
accepted = [[text, rows(text)] for text in texts if rows(text) is not None]
rejected = [text for text in texts if rows(text) is None]
with open(sys.argv[1], "w") as out:
    json.dump({"accepted": accepted, "rejected": rejected}, out, ensure_ascii=False, separators=(",", ":"))
    out.write("\n")
print(len(accepted), "accepted,", len(rejected), "rejected")

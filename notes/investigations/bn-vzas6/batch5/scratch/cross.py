"""Run both ports of a function on the same random input and report where they differ."""
import json
import random
from datetime import UTC, datetime

from models import port
from tdiff import run, source

r = random.Random(3)
FILTER = "filter(((_, a, b)) ↦ a ≠ b, map(((i, x)) ↦ (i, {}, want[i]), seq.enumerate(xs)))"
SEQ = "use std.seq as seq\n"


def compare(name, id, kind, call, xs, want, use=True):
    src = (SEQ if use else "") + source(id)
    run("x_" + name, src, f"mainX(xs: Seq {kind}, want: Seq String) → Seq (Int, String, String) ← " + FILTER.format(call), [xs, want])


ev = port("EvalEx-7c39c547")
xs, want = [], []
for _ in range(2000):
    s = "".join(r.choice("0123.eE+-xXaf ") for _ in range(r.randint(1, 9)))
    i = r.randrange(len(s))
    xs.append([s, i + 1])
    try:
        t = ev.parse_number_literal(s, i)
        want.append(f"ok {t.start_position} {t.value}")
    except ev.ParseException as e:
        want.append(f"err {e.start_position} {e.token_string}")
src_call = 'match parseNumberLiteral(x.0, x.1)\n    Ok(t) → f"ok {t.startPosition} {t.value}"\n    Err(e) → f"err {e.token.startPosition} {e.token.value}"'


def compare2(name, id, kind, body, xs, want, use=True):
    src = (SEQ if use else "") + source(id) + f"\n\nshow(x: {kind}) → String ←\n  {body}\n"
    run("x_" + name, src, f"mainX(xs: Seq {kind}, want: Seq String) → Seq (Int, String, String) ← " + FILTER.format("show(x)"), [xs, want])


compare2("evalex", "EvalEx-7c39c547", "(String, Int)", src_call, xs, want, False)

cm = port("ConfigMe-7bf10c51")
xs, want = [], []
for _ in range(2000):
    paths = ["".join(r.choice("ab.") for _ in range(r.randint(0, 4))) for _ in range(r.randint(0, 4))]
    b = cm.PropertyListBuilder()
    try:
        for p in paths:
            b.add(cm.Property(p, None))
        want.append("ok " + ",".join(p.path for p in b.create()))
    except cm.ConfigMeException as e:
        want.append("err " + str(e))
    xs.append(paths)
compare2("configme", "ConfigMe-7bf10c51", "(Seq String)", 'match createdPaths(x)\n    Ok(p) → f"ok {text.joinWith(",", p)}"\n    Err(e) → f"err {e}"', xs, want, False)

fr = port("frigga-126b52a5").AppVersion
xs, want = [], []
for _ in range(3000):
    s = "".join(r.choice(["a", "1", "-", "-", ".", "h", "/", "~", "h1", "_", "^", "-1.0-h2.3", "/J/12"]) for _ in range(r.randint(3, 10)))
    a = fr.parse_name(s)
    xs.append(s)
    want.append("none" if a is None else "|".join([a.package_name, a.version] + ["?" if v is None else v for v in (a.build_job_name, a.build_number, a.commit)]))
compare2("frigga", "frigga-126b52a5", "String", 'match parseName(x)\n    None → "none"\n    Some(a) → text.joinWith("|", [a.packageName, a.version, getOr(a.buildJobName, "?"), getOr(a.buildNumber, "?"), getOr(a.commit, "?")])', xs, want, False)
print("frigga accepted", sum(w != "none" for w in want))

sp = port("java-solutions-8d81307e")
xs = [[r.randint(-5, 5) for _ in range(r.randint(1, 12))] for _ in range(1000)]
want = [",".join(map(str, sp.calculate_spans(x))) for x in xs]
compare2("spans", "java-solutions-8d81307e", "(Seq Int)", 'text.joinWith(",", map(n ↦ f"{n}", calculateSpans(x)))', xs, want, False) if False else None
src = "use std.text as text\n" + source("java-solutions-8d81307e") + '\n\nshow(x: Seq Int) → String ← text.joinWith(",", map(n ↦ f"{n}", calculateSpans(x)))\n'
run("x_spans", src, "mainX(xs: Seq (Seq Int), want: Seq String) → Seq (Int, String, String) ← " + FILTER.format("show(x)"), [xs, want])

dt = port("solarpositioning-4d35aecb")
xs = [[y, r.randint(1, 12)] for y in range(-1999, 3000, 7)]
nums = [dt.estimate(dt.YearMonth(*x)) for x in xs]
run("x_deltat", SEQ + source("solarpositioning-4d35aecb"),
    "mainX(xs: Seq (Int, Int), want: Seq Real) → Seq (Int, Real, Real) ← filter(((_, a, b)) ↦ not(b - 0.00000001 ≤ a ≤ b + 0.00000001), map(((i, x)) ↦ (i, getOr(estimate(x.0, x.1), 0.0), want[i]), seq.enumerate(xs)))",
    [xs, nums])

g = port("solarpositioning-79c00443")
xs, want = [], []
for _ in range(500):
    d = [r.randint(1990, 2110), r.randint(1, 12), r.randint(1, 28), r.randint(0, 23), r.randint(0, 59), r.randint(0, 59)]
    a = [r.uniform(-89, 89), r.uniform(-180, 180), r.uniform(0, 90), r.uniform(800, 1100), r.uniform(-20, 40)]
    p = g.calculate_solar_position(datetime(*d, tzinfo=UTC), *a)
    xs.append([dict(zip("year month day hour minute second".split(), d)), *a])
    want.append([p.azimuth, p.zenith_angle])
run("x_grena", SEQ + source("solarpositioning-79c00443"),
    "bad(a: AzimuthZenithAngle, w: (Real, Real)) → Bool ← not(w.0 - 0.0000001 ≤ a.azimuth ≤ w.0 + 0.0000001 and w.1 - 0.0000001 ≤ a.zenithAngle ≤ w.1 + 0.0000001)\n\n"
    "mainX(xs: Seq (UtcTime, Real, Real, Real, Real, Real), want: Seq (Real, Real)) → Seq (Int, AzimuthZenithAngle, (Real, Real)) ← filter(((_, a, b)) ↦ bad(a, b), map(((i, x)) ↦ (i, getOr(calculateSolarPosition(x.0, x.1, x.2, x.3, x.4, x.5), ⟨azimuth: 0.0 ∥ zenithAngle: 0.0⟩), want[i]), seq.enumerate(xs)))",
    [xs, want])

js = port("JSONata4Java-1485a41c")
xs, want = [], []
for n in range(1500):
    pair = n % 2
    items = []
    for k in range(2 if pair else r.randint(0, 6)):
        item = {"k": k, "s": r.choice(["", "a", "b", "é", "Z"]), "n": r.choice([1, 2.5, -3, 10]), "b": r.random() < 0.5}
        if pair:
            for f in "snb":
                if r.random() < 0.4:
                    del item[f]
                elif r.random() < 0.2:
                    item[f] = r.choice(["x", 7, True, None])
        items.append(item)
    fields = [(f, r.choice(["ASC", "DESC"])) for f in r.sample("snb", r.randint(1, 3))]
    got = js.order_by(items, [js.OrderByField(f, js.OrderByOrder[o]) for f, o in fields])
    xs.append([json.dumps(items), fields])
    want.append(",".join(str(i["k"]) for i in got))
src = "use std.text as text\n" + source("JSONata4Java-1485a41c") + '''

kOf(j: json.Json) → String ← match get("k", j)
  Some(json.Number(n)) → json.decimalSpelling(n)
  _ → "?"

show(x: (String, Seq (String, String))) → String ←
  fields ← map(((n, o)) ↦ ⟨name: n ∥ order: if o = "ASC" then ASC else DESC⟩, x.1)
  match json.decodeText(x.0, json.defaults())
    Ok(json.List(items)) → text.joinWith(",", map(kOf, orderBy(items, fields)))
    _ → "bad"
'''
run("x_jsonata", src, "mainX(xs: Seq (String, Seq (String, String)), want: Seq String) → Seq (Int, String, String) ← " + FILTER.format("show(x)"), [xs, want])

dv = port("dotenv-java-bbfbcfa6")
xs, want = [], []
for _ in range(2500):
    s = "".join(r.choice(["a", "=", '"', "'", "#", " ", "b", "\t", "\u00a0", "\u0001", "////", "-", "."]) for _ in range(r.randint(1, 10)))
    if r.random() < 0.7:
        s = "k=" + s
    try:
        out = dv.DotenvParser(lambda: [s]).parse()
    except dv.DotenvException as e:
        out = str(e)
    except IndexError:
        continue
    xs.append(s)
    want.append(out if isinstance(out, str) else "|".join(f"{k}~{v}" for k, v in out))
compare2("dotenv", "dotenv-java-bbfbcfa6", "String", 'match parse([x], true)\n    Ok(es) → text.joinWith("|", map(e ↦ f"{e.key}~{e.value}", es))\n    Err(e) → e', xs, want, False)

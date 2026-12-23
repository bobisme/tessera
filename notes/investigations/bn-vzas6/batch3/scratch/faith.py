"""Append review cases to copies of the ports. Expected values come from Python models that I wrote from the upstream source."""
import base64, json, math, pathlib, random, re, subprocess, sys
here = pathlib.Path(__file__).resolve().parent
root = here.parent.parent
T = str(root / "bin" / "tessera")
out = here / "f"
out.mkdir(exist_ok=True)
random.seed(77)
q = lambda s: json.dumps(s, ensure_ascii=False)
B = lambda b: "true" if b else "false"
cases = {}

# Codec-1, rules parsed from the Java text
import subprocess as sp
java = sp.run(["git", "-C", str(root / "upstream/d/commons-codec"), "show",
               "52d82d1dfff8c2b2ded9d843e0b03017af6d747c:src/java/org/apache/commons/codec/language/Caverphone.java"],
              capture_output=True, text=True).stdout
rules = re.findall(r'^\s*txt = txt\.replaceAll\("([^"]*)", "([^"]*)"\);', java, re.M)
print("caverphone rules", len(rules))
def cav(t):
    if not t: return "1" * 10
    t = t.lower()
    for a, b in rules: t = re.sub(a.replace("$", r"\Z"), b, t)
    return (t + "1" * 10)[:10]
ws = ["", "mbmb", "gnat", "enough", "ssttppkkffmmnn", "whittle", "Thumb", "yy", "y", "e", "ee", "aigh3", "R-o'l l", "wwhh", "ÉéSs", "cough e"]
ws += ["".join(random.choice("abcdefghijklmnopqrstuvwxyzeghtw") for _ in range(random.randint(1, 14))) for _ in range(300)]
cases["Codec-1"] = [f"caverphone({q(w)}) = {q(cav(w))}" for w in ws]

# Codec-2, a byte-by-byte model of encode with a list of reads between the pieces
STD = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
def enc(pieces, ll, sep, url, drain):
    tab = STD[:62] + "-_" if url else STD
    buf, res, x, mod, line = "", "", 0, 0, 0
    for p in pieces:
        if drain: res += buf; buf = ""
        for b in p:
            mod = (mod + 1) % 3; x = ((x << 8) + b) & 0xffffffff
            if mod == 0:
                buf += "".join(tab[(x >> s) & 63] for s in (18, 12, 6, 0)); line += 4
                if ll > 0 and ll <= line: buf += sep; line = 0
    if drain: res += buf; buf = ""
    if mod == 1: buf += tab[(x >> 2) & 63] + tab[(x << 4) & 63] + ("" if url else "==")
    if mod == 2: buf += tab[(x >> 10) & 63] + tab[(x >> 4) & 63] + tab[(x << 2) & 63] + ("" if url else "=")
    if ll > 0 and buf: buf += sep
    return res + buf
def by(p): return f"bytes.fromSeq(map(toByte, [{', '.join(map(str, p))}]))" if p else "empty()"
L = []
for _ in range(60):
    ps = [[random.randrange(256) for _ in range(random.randint(0, 9))] for _ in range(random.randint(1, 4))]
    ll, sep, url, dr = random.choice([-1, 0, 1, 3, 4, 5, 8, 10, 76]), random.choice(["\n", "\r\n", "", "$$"]), random.random() < .5, random.random() < .5
    e = f"⟨state: base64({ll}, encodeUtf8({q(sep)}), {B(url)}) ∥ read: empty()⟩"
    for p in ps:
        e = f"revStep({e}, {by(p)}, {B(dr)})"
    L.append(f"revEnd({e}, {B(dr)}) = encodeUtf8({q(enc(ps, ll, sep, url, dr))})")
cases["Codec-2"] = L
extra = {"Codec-2": """
type RevS ← ⟨state: Base64 ∥ read: Bytes⟩
revStep(s: RevS, piece: Bytes, drain: Bool) → RevS ←
  got ← if drain then s.state.output else empty()
  left ← if drain then empty() else s.state.output
  ⟨state: encode(⟨s.state ∥ output: left⟩, piece) ∥ read: seq.append(s.read, got)⟩
revEnd(s: RevS, drain: Bool) → Bytes ←
  got ← if drain then s.state.output else empty()
  left ← if drain then empty() else s.state.output
  seq.append(seq.append(s.read, got), finish(⟨s.state ∥ output: left⟩).output)
"""}

# Cli-2, burstToken
def burst(opts, token, stop, cur, eat):
    toks = []
    find = lambda ch: next((o for o in opts if o[0] == ch.removeprefix("-")), None) or next((o for o in opts if o[1] == ch.removeprefix("-")), None)
    for i in range(1, len(token)):
        o = find(token[i])
        if o:
            toks.append("-" + token[i]); cur = o
            if o[2] and len(token) != i + 1: toks.append(token[i + 1:]); break
        elif stop:
            if cur and cur[2]: toks.append(token[i:]); cur = None
            else: eat = True; toks += ["--", token[i:]]
        else: toks.append(token); break
    return toks, cur, eat
O = [("a", None, False), ("b", "x", True), ("c", "copt", False), ("d", None, True)]
opt = lambda o: f"⟨opt: {q(o[0])} ∥ longOpt: {'Some(' + q(o[1]) + ')' if o[1] else 'None()'} ∥ hasArg: {B(o[2])}⟩"
some = lambda o: f"Some({opt(o)})" if o else "None()"
L = []
for _ in range(80):
    tok = "-" + "".join(random.choice("aabcdxz-") for _ in range(random.randint(0, 6)))
    stop, cur, eat = random.random() < .6, random.choice([None] + O), False
    t, c, e = burst(O, tok, stop, cur, eat)
    L.append(f"burstToken(optionsOf([{', '.join(map(opt, O))}]), ⟨tokens: [] ∥ currentOption: {some(cur)} ∥ eatTheRest: false⟩, {q(tok)}, {B(stop)}) = ⟨tokens: {json.dumps(t)} ∥ currentOption: {some(c)} ∥ eatTheRest: {B(e)}⟩")
cases["Cli-2"] = L

cases["Cli-1"] = [
    'getOptionValue(given([⟨opt: Some("-d") ∥ longOpt: None() ∥ values: ["1"]⟩]), "---d") = Some("1")',
    'getOptionValue(cli13(), "--debug") = Some("true")', 'not hasOption(cli13(), "---d")',
    'getOptionValues(given([short("x", [])]), "x") = None()', 'getOptionValue(given([short("x", [])]), "x") = None()',
    'getOptionValue(given([short("x", ["1"]), short("x", ["2"])]), "x") = Some("1")', 'hasOption(given([short("", [])]), "-")']

num = {"4.5": 4.5, ".5": .5, "5.": 5., "-.5": -.5, "+5.e3": 5000., ".5e1": 5., ".": None, " 1.5 ": 1.5, "1.5f": 1.5, "1.5dd": None, "1.d": 1., "1.5.2": None,
       "e.5": None, "1.e": None, ".e3": None, "-.": None, "1.5 d": None, "1e5.5": None, "1.5E-3D": .0015, "": None, "-.d": None, "0.0": 0., "1,5.0": None}
cases["Cli-3"] = [f"createNumber(Some({q(k)})) = " + ("None()" if v is None else f"Some(Double({v!r}))") for k, v in num.items()]
cases["Cli-3"] += [f"createNumber(Some({q(k)})) = " + ("None()" if v is None else f"Some(Long({v}))") for k, v in
                   {"12": 12, "-9223372036854775808": -2**63, "9223372036854775808": None, " 12": None, "12L": None, "": None, "NaN": None, "1e3": None}.items()]
cases["Cli-3"].append("createNumber(None()) = None()")

cases["Csv-2"] = ['get(recordWith(header()), "nope") = Ok(None())', 'get(⟨values: [] ∥ mapping: Some(mapFromEntries([("a", 0)]))⟩, "a") = Err(IllegalArgument("Index for header \'a\' is 0 but CSVRecord only has 0 values!"))',
                  'get(recordWith([("a", 0), ("b", 0)]), "b") = Ok(Some("first"))']
cases["Csv-6"] = ['mapEntries(putIn(recordWithHeader(), mapFromEntries([("second", Some("old")), ("k", None())]))) = [("second", Some("B")), ("k", None()), ("first", Some("A")), ("third", Some("C"))]',
                  'mapEntries(toMap(⟨values: [None()] ∥ mapping: Some(mapFromEntries([("a", 0), ("b", 5)]))⟩)) = [("a", None())]']
cases["Csv-4"] = ['getHeaderMap(withHeader(["b", "a"])) = Some(mapFromEntries([("a", 1), ("b", 0)]))']

def f4(lookup, s, i):
    m = dict(lookup); sh = min(map(lambda p: len(p[0]), lookup), default=10**9); lo = max(map(lambda p: len(p[0]), lookup), default=0)
    mx = len(s) - i if i + lo > len(s) else lo
    for n in range(mx, sh - 1, -1):
        if s[i:i + n] in m: return n, m[s[i:i + n]]
    return 0, ""
L = []
for _ in range(60):
    lk = [("".join(random.choice("ab") for _ in range(random.randint(0, 3))), random.choice("XYZ") * random.randint(0, 2)) for _ in range(random.randint(0, 4))]
    s = "".join(random.choice("abc") for _ in range(random.randint(0, 6))); i = random.randint(0, len(s))
    n, t = f4(lk, s, i)
    lt = "[" + ", ".join(f"({q(a)}, {q(b)})" for a, b in lk) + "]"
    L.append(f"translate(lookupTranslator({lt}), {q(s)}, {i}) = ⟨consumed: {n} ∥ text: {q(t)}⟩")
cases["Lang-4"] = L

def loc(s):
    n = len(s); lo = lambda c: "a" <= c <= "z"; up = lambda c: "A" <= c <= "Z"
    if n < 2: return None
    if s[0] == "_":
        if n < 3 or not (up(s[1]) and up(s[2])): return None
        if n == 3: return "", s[1:3], ""
        if n < 5 or s[3] != "_": return None
        return "", s[1:3], s[4:]
    if not (lo(s[0]) and lo(s[1])): return None
    if n == 2: return s, "", ""
    if n < 5 or s[2] != "_": return None
    if s[3] == "_": return s[:2], "", s[4:]
    if not (up(s[3]) and up(s[4])): return None
    if n == 5: return s[:2], s[3:5], ""
    if n < 7 or s[5] != "_": return None
    return s[:2], s[3:5], s[6:]
S = {"", "_", "__", "_GB", "_GB_", "_GB_P", "_GBAP", "fr__", "fr__P", "fr__POSIX", "us_EN_a_b", "fr___", "_G", "ab_C", "ab_CD_"}
while len(S) < 120: S.add("".join(random.choice("ab__CD_") for _ in range(random.randint(1, 8))))
cases["Lang-5"] = [f"toLocale({q(s)}) = " + ("Ok(locale(" + ", ".join(map(q, r)) + "))" if (r := loc(s)) else f"invalid({q(s)})") for s in sorted(S)]

extra["Lang-6"] = """
revT(input: String, at: Int) → Translation ←
  match input[at]
    'X' → ⟨consumed: 2 ∥ text: "<x>"⟩
    'Y' → ⟨consumed: 0 ∥ text: "y"⟩
    'Z' → ⟨consumed: 3 ∥ text: ""⟩
    _ → ⟨consumed: 0 ∥ text: ""⟩
"""
def tr(s):
    o, i = "", 0
    while i < len(s):
        n, t = {"X": (2, "<x>"), "Y": (0, "y"), "Z": (3, "")}.get(s[i], (0, "")); o += t
        if n == 0: o += s[i]; i += 1
        else: i += n
    return o
cases["Lang-6"] = [f"translate(revT, {q(s)}) = {q(tr(s))}" for s in ["", "abXYcdZabX1", "XX", "ZZZa", "YXYa"] + ["".join(random.choice("abXYZ") for _ in range(9)) for _ in range(40)]]

N = lambda n: f"Number({n})"
cases["Mockito-1"] = [
    # varargs at the wrong index, as the Java does: position - indexOfVararg reads rawArguments from 0
    'captureArgumentsFrom([Plain(Capturing("a")), Localized(Capturing("b"))], ⟨isVarArgs: true ∥ rawArguments: [Number(1), ArrayOf([Number(7), Number(8)])]⟩) = [⟨captor: "a" ∥ value: Number(1)⟩, ⟨captor: "b" ∥ value: Number(1)⟩]',
    'captureArgumentsFrom([Localized(Capturing("a"))], ⟨isVarArgs: true ∥ rawArguments: [ArrayOf([Number(7)])]⟩) = [⟨captor: "a" ∥ value: ArrayOf([Number(7)])⟩]']
cases["Mockito-3"] = [
    'captureArgumentsFrom([Plain(Capturing("a")), Localized(Capturing("b")), Plain(Capturing("b")), Plain(Capturing("c"))], ⟨arguments: [Number(1)] ∥ varargs: Some([Number(7), Number(8)])⟩) = [⟨captor: "a" ∥ value: Number(1)⟩, ⟨captor: "b" ∥ value: Number(7)⟩, ⟨captor: "b" ∥ value: Number(8)⟩, ⟨captor: "c" ∥ value: Number(7)⟩, ⟨captor: "c" ∥ value: Number(8)⟩]',
    'captureArgumentsFrom([Plain(Equals(Null))], ⟨arguments: [Null, Null] ∥ varargs: None()⟩) = []']
cases["Mockito-2"] = ['newTimer(-5) = Err(FriendlyReminder("\\n\\nDon\'t panic! I\'m just a friendly reminder!\\nIt is impossible for time to go backward, therefore...\\nYou cannot put negative value of duration: (-5)\\nas argument of timer methods (after(), timeout())\\n"))',
                      'countsAfter(10, 10) = Ok(true)', 'countsAfter(10, 11) = Ok(false)', 'isOk(newTimer(0))']

cases["Codec-4"] = ['base64Lines(3) = ⟨lineLength: 0 ∥ lineSeparator: encodeUtf8("\\r\\n") ∥ encodeSize: 6 ∥ decodeSize: 5 ∥ urlSafe: false⟩',
                    'base64Lines(79).lineLength = 76', 'base64Chunked(true) = ⟨lineLength: 76 ∥ lineSeparator: encodeUtf8("\\r\\n") ∥ encodeSize: 6 ∥ decodeSize: 5 ∥ urlSafe: true⟩',
                    'base64With(64, None(), true) = Ok(⟨lineLength: 0 ∥ lineSeparator: encodeUtf8("\\r\\n") ∥ encodeSize: 4 ∥ decodeSize: 3 ∥ urlSafe: true⟩)',
                    'separated(64, "_") = rejected("_")', 'separated(64, "-") = rejected("-")', 'isOk(separated(64, "~@[`{,"))']
cases["JacksonDatabind-12"] = ['not isCachable(⟨plain() ∥ valueTypeDeserializer: Some("t")⟩)', 'not isCachable(⟨plain() ∥ ignorableProperties: Some(setFromItems([]))⟩)']
cases["JacksonDatabind-16"] = ['add(mapFromEntries([("A", ⟨annotationType: "A" ∥ members: mapFromEntries([("x","1"),("y","2")])⟩)]), ⟨annotationType: "A" ∥ members: mapFromEntries([("y","2"),("x","1")])⟩).1 = false']
# useForType, all combinations
L = []
CL = [("java.lang.Object", 1, 0, 0), ("java.lang.String", 1, 1, 0), ("N", 0, 0, 0), ("J", 0, 0, 1), ("T", 1, 1, 1)]
for mode in ("JavaLangObject", "ObjectAndNonConcrete", "NonConcreteAndArrays", "NonFinal"):
    for (n, c, f, t) in CL:
        for d in (0, 1, 2):
            dd = 0 if mode in ("NonConcreteAndArrays", "NonFinal") else d
            # ArrayType: raw class is an array class, isConcrete() true, isFinal() true
            o, cc = (n == "java.lang.Object" and dd == 0), (c if dd == 0 else 1)
            r = {"JavaLangObject": o, "ObjectAndNonConcrete": o or (not cc and not t), "NonConcreteAndArrays": o or (not cc and not t), "NonFinal": not f and not t}[mode]
            L.append(f"useForType({mode}, ⟨element: ⟨name: {q(n)} ∥ isConcrete: {B(c)} ∥ isFinal: {B(f)} ∥ isTreeNode: {B(t)}⟩ ∥ arrayDepth: {d}⟩) = {B(r)}")
cases["JacksonDatabind-17"] = L

def bearer(auto, h):
    s, _, c = (h or "").partition(" ")
    bad = lambda d: f'Err(⟨statusCode: 403 ∥ detail: "{d}"⟩)' if auto else "Ok(None())"
    if not (h and s and c): return bad("Not authenticated")
    if s.lower() != "bearer": return bad("Invalid authentication credentials")
    return f"Ok(Some(⟨scheme: {q(s)} ∥ credentials: {q(c)}⟩))"
cases["fastapi-12"] = [f"httpBearer({B(a)}, {'None()' if h is None else 'Some(' + q(h) + ')'}) = {bearer(a, h)}" for a in (True, False)
                       for h in (None, "", " ", "Bearer", "Bearer ", " x", "bEARER a b", "Bearer  x", "Basic x", "Bearer\tx")]
cases["fastapi-11"] = ["isScalarField(plain(Other, []))", "isScalarField(plain(Other, [plain(Other, [plain(Other, [])])]))", "not isScalarField(plain(Other, [plain(Other, [plain(Dict, [])])]))",
                       "not isScalarField(plain(SequenceType, []))", "not isScalarField(Field(⟨shape: Mapping ∥ type: Other ∥ schema: Param ∥ subFields: []⟩))",
                       "not isScalarField(Field(⟨shape: Singleton ∥ type: Other ∥ schema: Body ∥ subFields: []⟩))"]
m = 'Model([⟨name: "a" ∥ alias: "A" ∥ value: Number(1) ∥ isSet: true⟩, ⟨name: "b" ∥ alias: "B" ∥ value: List([Model([⟨name: "c" ∥ alias: "C" ∥ value: Null ∥ isSet: false⟩])]) ∥ isSet: true⟩])'
cases["fastapi-3"] = [f'prepareResponseContent({m}, false, false) = dict([("a", Number(1)), ("b", List([dict([("c", Null)])]))])',
                      f'prepareResponseContent(List([{m}]), false, true) = List([dict([("A", Number(1)), ("B", List([dict([])]))])])',
                      f'prepareResponseContent(dict([("k", dict([("j", {m})]))]), false, false) = dict([("k", dict([("j", dict([("A", Number(1)), ("B", List([dict([("C", Null)])]))]))]))])']
cases["spacy-1"] = ['addCodes(mapFromEntries([("E1", "x"), ("__a", "y")]), "__a") = None()', 'addCodes(mapFromEntries([("_a", "y")]), "_a") = Some("[_a] y")', 'addCodes(mapFromEntries([("E1", "x")]), "E2") = None()']

def ka(no, req, meth, ver, hs):
    d = {}
    for k, v in hs: d[k.lower()] = d[k.lower()] + "," + v if k.lower() in d else v
    if no: return False
    c = d.get("connection"); c = c.lower() if c is not None else None
    if ver == "HTTP/1.1": return c != "close"
    if "content-length" in d or d.get("transfer-encoding", "").lower() == "chunked" or (meth if req else None) in ("HEAD", "GET"): return c == "keep-alive"
    return False
L = []
for _ in range(150):
    no, req = random.random() < .1, random.random() < .6
    meth, ver = random.choice(["GET", "HEAD", "POST", "get"]), random.choice(["HTTP/1.1", "HTTP/1.0", "HTTP/1.0"])
    hs = [(random.choice(["Connection", "connection", "Content-Length", "Transfer-Encoding", "X"]), random.choice(["close", "Keep-Alive", "keep-alive", "Chunked", "0", ""])) for _ in range(random.randint(0, 4))]
    line = f'request({q(meth)}, {q(ver)})' if req else f'ResponseStartLine(⟨version: {q(ver)} ∥ code: 200 ∥ reason: "GET"⟩)'
    L.append(f"canKeepAlive({B(no)}, {line}, httpHeaders([{', '.join(f'({q(a)}, {q(b)})' for a, b in hs)}])) = {B(ka(no, req, meth, ver, hs))}")
cases["tornado-13"] = L

def upd(cb, nxt, cur):
    s = cb / 1000.0
    return nxt + (math.floor((cur - nxt) / s) + 1) * s if nxt <= cur else nxt + s
L = []
for _ in range(80):
    cb, n = random.choice([1, 10, 333.3, 1000, 10000]), random.uniform(0, 2e9); c = n + random.choice([0, 1, -1, 30]) * random.random()
    L.append(f"updateNext({float(cb)!r}, {n!r}, {c!r}) = {upd(cb, n, c)!r}")
cases["tornado-5"] = L

only = sys.argv[1:]
for pid, cs in sorted(cases.items()):
    if only and pid not in only: continue
    src = (root / "ports" / pid / "port.tes").read_text().rstrip() + "\n" + extra.get(pid, "")
    for i, c in enumerate(cs): src += f'\ntest "rev{i}"\n  assert {c}\n'
    f = out / (pid.lower().replace("-", "_") + ".tes")
    f.write_text(src)
    r = subprocess.run([T, "test", str(f)], capture_output=True, text=True, timeout=900)
    lines = (r.stdout + r.stderr).splitlines()
    bad = [i for i, l in enumerate(lines) if l.startswith("FAIL")]
    print(pid, len(cs), "mine;", next((l for l in lines if l.startswith("unit:")), lines[:3]))
    for i in bad[:6]:
        m2 = re.search(r'"rev(\d+)"', lines[i]); print("   ", lines[i:i + 3], cs[int(m2.group(1))][:300] if m2 else "")
missing = {p.name for p in (root / "ports").iterdir() if p.is_dir()} - set(cases)
print("no cases:", missing)

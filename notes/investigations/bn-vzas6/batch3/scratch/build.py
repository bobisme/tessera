import json, pathlib, re
here = pathlib.Path(__file__).resolve().parent
rev = here.parent
ports = rev.parent / "ports"
meta = {p.parent.name: json.loads(p.read_text()) for p in ports.glob("*/meta.json")}

skips = [
 ("tornado-1", "effects", "effects", "Read the fix: set_nodelay sets an option on a live socket."),
 ("tornado-2", "effects", "effects", "write_headers writes to a stream. The changed condition is pure, but it is not a function of its own."),
 ("tornado-3", "effects", "effects", "close changes a cache shared between clients."),
 ("tornado-4", "effects", "effects", "Read get after the fix (83 lines): it serves a file. The range arithmetic is pure but inline."),
 ("tornado-6", "effects", "effects", "Registers and closes event loops."),
 ("tornado-7", "effects", "effects", "Submits work to threads."),
 ("tornado-8", "effects", "effects", "Accepts a network connection and answers it."),
 ("tornado-9", "size", "library", "Measured: url_concat is 38 lines, 15 of them docstring, so it is not too long itself. What is missing is URL parsing and encoding; the functions of Python's urllib.parse behind it are about 410 lines. That is a library that Tessera lacks (stdlib/1/http.tes has only get). Under `size` one would have to count the standard library as helpers."),
 ("tornado-10", "effects", "effects", "Object lifetime of a connection handler."),
 ("tornado-11", "effects", "effects", "Reads the body from a stream."),
 ("tornado-12", "effects", "effects", "Network requests and futures."),
 ("tornado-14", "effects", "effects", "The current event loop of a thread."),
 ("tornado-15", "effects", "effects", "validate_absolute_path calls isdir, exists and isfile. The changed prefix test is pure but inline."),
 ("tornado-16", "effects", "effects", "Futures and garbage collection."),
 ("fastapi-1", "size", "size", "Measured: jsonable_encoder is 137 lines, plus pydantic. It is recursive. A probe of its shape (encoder_rec) is accepted when each call takes a field or item; `encode(Dict(... fields))`, as upstream calls itself on obj.dict(), is refused, but a direct form exists. So not `language`."),
 ("fastapi-2", "effects", "effects", "Appends to the routes of a router."),
 ("fastapi-4", "size", "size", "Measured: get_openapi_path is 115 lines before its helpers."),
 ("fastapi-5", "library", "library", "create_cloned_field (68 lines) creates pydantic classes at run time. It recurses into sub-fields; that kind of recursion is accepted (fastapi-11 has it)."),
 ("fastapi-6", "effects", "effects", "Awaits the contents of uploaded files."),
 ("fastapi-7", "library", "library", "Wraps pydantic errors in a Starlette response. The only new helper it calls is jsonable_encoder, which is itself too long."),
 ("fastapi-8", "effects", "effects", "Changes the routes of a router."),
 ("fastapi-9", "library", "library", "create_model builds a pydantic class at run time. The added media-type choice is pure but inline."),
 ("fastapi-10", "library", "library", "field.validate is pydantic validation. It also needs jsonable_encoder."),
 ("Lang-1", "size", "size", "Measured: createNumber is 174 lines after this fix; the log says about 140."),
 ("Lang-3", "size", "size", "The same function, 165 lines after this fix."),
 ("Csv-1", "effects", "effects", "ExtendedBufferedReader.read reads and counts on a shared reader."),
 ("Csv-3", "effects", "effects", "readEscape reads the next character from the lexer's reader. Its mapping of one character is pure, but it is not a function of its own."),
 ("Csv-5", "effects", "effects", "println appends to the caller's output."),
 ("Codec-3", "size", "size", "Measured: handleG is 52 lines, handleGH 30, and they need isVowel, charAt, contains and the result class. This is over 80, but it is the closest size decision."),
 ("JacksonDatabind-1", "effects", "effects", "Writes to a JSON generator."),
 ("JacksonDatabind-2", "effects", "effects", "Appends to a shared token buffer."),
 ("JacksonDatabind-3", "effects", "effects", "Moves a parser that the caller also uses."),
 ("JacksonDatabind-4", "effects", "effects", "The same function as JacksonDatabind-3."),
 ("JacksonDatabind-5", "library", "library", "getDeclaredMethods and findSuperTypes: Java reflection."),
 ("JacksonDatabind-6", "library", "library", "Every path ends in SimpleDateFormat.parse, and std.time has no date parser. parseAsISO8601 is also 99 lines, so `size` would hold too."),
 ("JacksonDatabind-7", "effects", "effects", "Moves a parser and fills a buffer."),
 ("JacksonDatabind-8", "library", "library", "Needs isAssignableFrom, and _fixAccess changes the access of a Java member. The rest is pure on the collector's state; with the modelling accepted in JacksonDatabind-17 (answers of reflection as fields) this could have been accepted. Not `language`."),
 ("JacksonDatabind-9", "effects", "effects", "Writes a key to a generator."),
 ("JacksonDatabind-10", "effects", "effects", "Calls a getter and writes to a generator."),
 ("JacksonDatabind-11", "library", "library", "Resolves Java type variables. It recurses through _constructType, which is much longer."),
 ("JacksonDatabind-13", "effects", "effects", "Fills the table of object IDs of the context; the other hunk binds an object."),
 ("JacksonDatabind-14", "effects", "effects", "Fills a cache shared between threads."),
 ("JacksonDatabind-15", "effects", "effects", "The StdDelegatingSerializer methods write to a generator or ask a provider. The first hunk adds the one-line isJavaLangObject."),
]

G, A, N = "genuine", "avoidable", "not a workaround"
S, L = "small", "large"
BRK = "Probes brk and brk2: a list whose `]` stands in column one is refused with `expected an identifier`; two spaces before it are accepted. The same tokens are written, so this is layout, not a workaround. That `tessera fmt` puts the bracket back in column one and breaks the file is a tool defect; I reproduced it on this port."
OPTN = "Probe alias: `unguarded type alias cycle: Option`. A record named Option hides the built-in type in its own fields."
MATCHER = "Probe recty: `unguarded recursive type`. A case cannot hold its own type directly, and Arr(Seq J) would allow no or many matchers. Large by the definition because it adds a type."
FLAT = "Probe flatmap: no export 'flatMap' in std.seq."

# port: (faithful, notes, [recorded labels in order: verdict, kind, cost, why], [added: wanted, verdict, kind, cost, why])
P = {
"tornado-5": (True, "80 random calls agree with a Python model of _update_next, bit for bit.", [], []),
"tornado-13": (True, "150 random messages agree with a Python model of _can_keep_alive and HTTPHeaders.add.", [
  (G, "language", S, "Probe recpat: `pattern does not match subject type`. A record pattern must name every field, and `..` works only in lists.")], [
  ("mapValues(text.joinWith(\",\"), multimap)", G, "library", S, "Wrote mapFromEntries(map(((name, values)) ↦ (name, ...), mapEntries(...))). Probe mapvalues: no export 'mapValues' in std.collections; only std.segmented has one.")]),
"fastapi-3": (True, "Three nested inputs of mine agree with the source, including by_alias, which is not passed on. BaseModel.dict is a small model of pydantic, as meta.json says.", [
  (N, "language", S, BRK.replace("I reproduced it on this port.", "I reproduced it on Codec-1 and Codec-2; this port's final layout survives fmt.")),
  (G, "library", L, "Probes optmap and callmatch: map refuses an Option, and a match cannot stand inside a call. As written it is two matches, six added lines. ONLY IN A TEST HELPER of the author's own. A shorter helper exists: if item takes Option Content, the caller writes Some(Number(1)) and no mapping is needed (probe f3_alt passes). I left it genuine because the missing operation is real; it is the first entry to drop under a stricter reading.")], [
  ("mapValues(v ↦ prepareResponseContent(v, true, excludeUnset), entries)", G, "library", S, "Twice in the ported code: Dict(mapFromEntries(map(((k, v)) ↦ (k, ...), mapEntries(entries)))). Probe mapvalues: not in std.collections.")]),
"fastapi-11": (True, "Six inputs of mine agree, including nested unions, which no test covers. The two test cases are the same input and both expect false, so the port's own tests would pass for a function that always returns false.", [
  (G, "language", S, "Probe dupcase: `duplicate binding`. Two variants in a module cannot share a case name.")], [
  ("type Field ← ⟨shape: Shape ∥ type: FieldType ∥ schema: Schema ∥ subFields: Seq Field⟩", G, "language", S, "Wrote Field ← Field(⟨...⟩). Probe recrec: `unguarded type alias cycle: Field`, although the recursion goes through Seq. A record needs a wrapping case to be recursive. It adds no line, but every pattern and value has the wrapper.")]),
"fastapi-12": (True, "20 inputs agree, including an empty header, no space, two spaces and a tab.", [], []),
"spacy-1": (True, "Three inputs of mine agree. The fix (names that start with two underscores) is covered by no upstream test that the port could keep, and meta.json says so.", [
  (G, "language", S, "Probes retfn and curried_text: a signature cannot return a function. Without a signature `test` passes but `check` fails.")], []),
"Lang-4": (True, "60 random tables and texts agree with a model of the Java, including empty keys and an index at the end.", [
  (G, "library", S, "Probe findmap: no export 'findMap'. The key is looked up twice.")], []),
"Lang-5": (True, "120 random and hand-picked names agree with a model of the Java for ASCII. For other letters the port refuses what Java accepts; meta.json says so.", [
  (G, "library", S, "Probe upper: no export 'isUpper', and std.text has no upper either. It changes the behavior for letters outside ASCII.")], [
  ("text.drop(4, str)", A, "library", L, "The port adds the function `from` for the rest of a text. seq.drop(4, str) works on a String; with it, and without `from`, all 25 cases pass (f/alt_lang5.tes). GUIDE.md lists seq.drop only for sequences, so this is hard to find.")]),
"Lang-6": (True, "45 texts with a translator that reads 0, 2 or 3 characters agree with a model of the loop. The difference after characters outside the BMP is a remaining Java bug and is in meta.json.", [
  (G, "language", L, "Probe recint: recursion on a position is refused. I also tried recursion on the rest of the list with seq.drop: it is accepted (l6_reclist), but not for a function that takes the translator as a parameter (rec_fnparam). loopFuel needs a fuel count and a branch that cannot happen (l6_fuel). As written it adds a type and a function. The same fold fits in one function without them (l6_nested), so part of the cost is the author's choice; skipping positions by a count remains."),
  (G, "language", S, "Probes ifrec, ifrec2, l6_ifone and tuple_if: an `if` with a new record or tuple in an arm fails with `operation does not accept a product`. ONLY IN A TEST HELPER."),
  (G, "language", S, "Probe retfn: a signature cannot return a function. ONLY IN A TEST HELPER.")], []),
"Mockito-1": (True, "Two inputs of mine agree, including the wrong vararg index that the Java still has after this fix. The port keeps that bug on purpose and says so.", [
  (G, "language", L, MATCHER + " Mockito-3 has the same workaround: it ports the next fix of the same method."),
  (G, "library", S, FLAT)], []),
"Mockito-2": (True, "The full message, a duration of 0 and both sides of the time limit agree with the source.", [], []),
"Mockito-3": (True, "An input with two captors, one of them twice, agrees with the source, apart from the order between captors, which Java does not define.", [
  (G, "language", L, MATCHER + " It also needs actualMatcher to unwrap both cases, which the Java has as getActualMatcher. The same workaround as Mockito-1, for a later fix of the same method: count them as one finding."),
  (G, "library", S, FLAT)], []),
"Cli-1": (True, "Seven inputs of mine agree, including three hyphens and an option without values.", [
  (G, "language", S, OPTN)], [
  ("option ← resolveOption(line, opt)?   # or andThen", G, "library", S, "getOptionValue matches on Some and None only to pass None on. Probe optq: `postfix ? requires Result; handle Option explicitly`, and no andThen exists. Two more lines.")]),
"Cli-2": (True, "80 random tokens with and without stopAtNonOption agree with a model of the Java, for tokens, currentOption and eatTheRest. The port's own tests never set stopAtNonOption.", [
  (G, "library", S, "Probe orelse: no such export, and getOr unwraps."),
  (G, "language", S, OPTN + " The same as in Cli-1.")], [
  ("seq.filterMap(option ↦ ..., options)", A, "library", L, "The test helper optionsOf adds a function, longEntry, that returns a list of zero or one entries, and joins the lists. A map over a filter does it in one line; with that, all 12 cases pass (f/alt_cli2.tes). Only in a test helper.")]),
"Cli-3": (True, "32 texts agree with what Double.valueOf and Long.valueOf do by their documentation, including -.5, 5.e3, 1.5dd and the limits of Long.", [
  (G, "library", S, "Probes toopt and optmap. Two matches of three lines where one expression was wanted."),
  (G, "library", L, "Probes real_a and real_b: parseReal returns ExpectedDigit for .5 and 5. as GUIDE.md says. Adds startsWithDigit, endsInDigit and three lines. withoutSuffix is rightly not counted.")], []),
"Csv-2": (True, "Three inputs of mine agree, including the message for a record without values.", [
  (G, "library", S, "Probe optqres: ? refuses an Option, and no okOr exists. Three nested matches, still short and readable.")], []),
"Csv-4": (True, "One input of mine agrees. The function is one line, so the port says little about the language.", [], [
  ("mapKeys(columns)", G, "library", S, "Wrote map(entry ↦ entry.0, mapEntries(columns)). Probe mapkeys: no such export. ONLY IN A TEST HELPER.")]),
"Csv-6": (True, "Two inputs of mine agree: a map that already has some keys, and a null value.", [
  (G, "language", L, "Probes req to req5: a field of a parameter, in parentheses or in a lambda, is refused in `requires`; a call to a predicate is accepted (req6). Large ONLY because it adds one small function, hasHeader, of one line.")], [
  ("if col < length(record.values) then mapInsert(name, record.values[col], all) else all", A, "language", L, "The port adds the function putValue, because a match cannot stand in a lambda inside brackets. The `if` above fits in the fold and follows the Java; with it, all five cases pass (f/alt_csv6.tes).")]),
"Codec-1": (True, "316 words agree with a Python version that takes its 57 rules from the Java source.", [
  (G, "library", L, "std.text has only exact text, and no regular expressions exist in std. Adds the four-case Rule, rewrite, squeeze and eight more rules; with patterns a list of pairs and one fold would do."),
  (N, "language", S, BRK)], []),
"Codec-2": (True, "60 random runs (nine line lengths, four separators, both alphabets, with and without reading between pieces) agree with a byte-by-byte model of the Java. The buffer handling is replaced by appending, as meta.json says; the fix (no separator for empty output) is in the port.", [
  (G, "language", S, "Probe shift: `expected a name, found '>'`. No shift or bit operation in the language or std."),
  (G, "language", S, "Probes bytel and bytel2: integer literals are not accepted as Seq Byte, also not under a declared type. Only in test data here."),
  (A, "library", S, "Probe chunkb: refused on Bytes. But seq.chunks(3, bytes.toSeq(waiting)) works; the port rewritten with it and seq.mapIndexed passes its tests (f/alt_codec2.tes)."),
  (N, "language", S, BRK + " The text of this entry is copied from Codec-1: this port has no rules().")], []),
"Codec-4": (True, "Seven inputs of mine agree, including a line length of 3 (rounded to 0, but encodeSize 6). The fix itself is one line, the default of Base64().", [
  (G, "language", L, "Probes deflt and overl: no default parameters, and two functions cannot share a name. THE WEAKEST LARGE ENTRY: upstream also has five constructors, so the port is no longer than the original, only the names differ. A settings record with defaults(), as in std.csv, also works (probe b64_defaults), but adds a type and a function itself.")], []),
"JacksonDatabind-12": (True, "Two inputs of mine agree, for the two fields that no test covers.", [], []),
"JacksonDatabind-16": (True, "One input of mine agrees: equal members in another order do not change the map.", [], []),
"JacksonDatabind-17": (True, "All 60 combinations of mode, five classes and depth 0 to 2 agree with a model of useForType and ArrayType.", [
  (G, "language", S, "Probe recty: `unguarded recursive type`. No type or function was added; class and depth are arguably the better model. With Seq, recursion through the content works (probe jd17_seq).")], []),
}
out = {"skips": [dict(id=i, authorReason=a, reason=r, why=w) for i, a, r, w in skips], "ports": []}
assert set(P) == set(meta) and len(P) == 24
for pid, (ok, notes, rec, add) in P.items():
    ws = meta[pid]["workarounds"]
    assert len(ws) == len(rec), pid
    lst = [dict(wanted=w["wanted"], recorded=True, verdict=v, kind=k, cost=c, why=y) for w, (v, k, c, y) in zip(ws, rec)]
    lst += [dict(wanted=w, recorded=False, verdict=v, kind=k, cost=c, why=y) for w, v, k, c, y in add]
    out["ports"].append(dict(id=pid, faithful=ok, notes=notes, workarounds=lst))
# every skip in the logs is here, with the author's reason
logs = {}
for f in ports.glob("*-log.md"):
    for line in f.read_text().splitlines():
        c = [x.strip() for x in line.strip("|").split("|")]
        if len(c) < 2 or not line.startswith("|"): continue
        m = re.fullmatch(r"([A-Za-z]+)[ -](\d+)", c[0])
        r = re.search(r"\b(size|effects|library|language)\b", line)
        if m and not re.search(r"\| *accepted", line) and r: logs[f"{m[1]}-{m[2]}"] = r[1]
mine = {s["id"]: s["authorReason"] for s in out["skips"]}
assert logs == mine, (set(logs.items()) ^ set(mine.items()))
(rev / "review.json").write_text(json.dumps(out, ensure_ascii=False, indent=1) + "\n")
from collections import Counter
print("skips author", Counter(mine.values()), "review", Counter(s["reason"] for s in out["skips"]), len(mine))
allw = [(p["id"], w) for p in out["ports"] for w in p["workarounds"]]
print("author", Counter(w["cost"] for m in meta.values() for w in m["workarounds"]))
for r in (True, False): print("recorded", r, Counter((w["verdict"], w["cost"]) for _, w in allw if w["recorded"] == r))
print("genuine", Counter((w["kind"], w["cost"]) for _, w in allw if w["verdict"] == "genuine"))
print("large", [(i, w["kind"]) for i, w in allw if w["verdict"] == "genuine" and w["cost"] == "large"])
print("no genuine", [p["id"] for p in out["ports"] if not any(w["verdict"] == "genuine" for w in p["workarounds"])])
print("cost changed", [(i, w["wanted"]) for i, w in allw if w["recorded"] and w["cost"] != next(x["cost"] for x in meta[i]["workarounds"] if x["wanted"] == w["wanted"])])

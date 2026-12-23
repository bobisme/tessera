# Writes ../review.json. Workaround texts come from meta.json, in its order.
import json
from collections import Counter
from pathlib import Path
B4 = Path('/home/bob/.cache/tessera-ready/b4')

AUTHOR = {
 'effects': 'Hexo-1 Hexo-2 Karma-2 Karma-5 Karma-6 Karma-11 Karma-12 Karma-13 Karma-14 Express-3 Shields-1 Mongoose-1 Mongoose-2 Mongoose-5 Mongoose-7 Mongoose-8 Mongoose-9 Pencilblue-3 Pencilblue-4 Closure-4',
 'library': 'Karma-1 Karma-3 Karma-4 Karma-8 Karma-10 Shields-4',
 'size': 'Hessian.js-2 Hessian.js-3 Hessian.js-4 Hessian.js-6 Hessian.js-7 Hessian.js-9 Mongoose-6 Mongoose-10 Pencilblue-1 Pencilblue-2 Eslint-2 Closure-1 Closure-2 Closure-3 Closure-5 Closure-6 Closure-7',
}
SM = 'Read the fix: createErrorFormatter reads source maps with the source-map package, which decodes them; Tessera has nothing like it.'
ENC = 'Read the fix and measured: it calls write, the encoder for every type; the encoder and decoder files have 251 to 403 code lines each. Recursion on nested values, which write needs, is accepted (round2/encodertree).'
DEC = 'Read the fix and measured: it calls read, the decoder for every type; the encoder and decoder files have 251 to 403 code lines each. Recursion on the remaining input is refused (recursion/decodercursor) but accepted with a list that shrinks at each level (round2/decoderfuel), so this is not language.'
SKIP = {
 'Hexo-1': 'Read the fix: generateConsole writes files, uses the clock and the database.',
 'Hexo-2': 'Read the fix: File.prototype.read and readSync read files.',
 'Karma-1': SM, 'Karma-3': SM, 'Karma-4': SM, 'Karma-8': SM,
 'Karma-2': 'Read the fix: parseProxyConfig creates proxy servers and logs.',
 'Karma-5': 'Read the fix: ProgressReporter changes state shared with its caller and writes to the terminal.',
 'Karma-6': 'Read the fix: processArgs looks for files, prints and can end the process.',
 'Karma-10': 'Read the fix: createIgnore matches globs with minimatch, a library that Tessera does not have.',
 'Karma-11': 'Read the fix: createPreprocessor reads files and calls plugins.',
 'Karma-12': 'Read the fix: the changed functions read files and serve HTTP.',
 'Karma-13': 'Read the fix: BaseBrowser starts and ends processes.',
 'Karma-14': 'Read the fix: Server.prototype._start runs a server.',
 'Hessian.js-2': DEC, 'Hessian.js-6': DEC, 'Hessian.js-9': DEC,
 'Hessian.js-3': ENC, 'Hessian.js-4': ENC, 'Hessian.js-7': ENC,
 'Express-3': 'Read the fix: res.format sets response headers and calls the handlers.',
 'Shields-1': 'Read the fix: handleRequest uses HTTP headers, timers and a shared request cache.',
 'Shields-4': 'Read the fix: makeBadge needs doT templates compiled at run time, SVGO and text widths from a font library.',
 'Mongoose-1': 'Read the fix: Model.compile creates a class bound to a database connection.',
 'Mongoose-2': 'Read the fix: populate runs database queries.',
 'Mongoose-5': 'Read the fix: _cast changes live documents to link them to their parent.',
 'Mongoose-6': 'Read the fix and measured code lines: SchemaArray 37, SchemaType 17, clone 28, then cloneObject, cloneArray and the classes of all schema types: over 80.',
 'Mongoose-7': 'Read the fix: _findAndModify runs a database command.',
 'Mongoose-8': 'Read the fix: Document.prototype.update writes to the database.',
 'Mongoose-9': 'Read the fix: define installs getters and setters on a shared prototype.',
 'Mongoose-10': 'Read the fix and measured code lines: one changed line, but Document.toObject with its helpers has 57, and clone 28 before cloneObject and cloneArray: over 80.',
 'Pencilblue-1': 'Read the fix and measured: 104 code lines with its helpers.',
 'Pencilblue-2': 'Read the fix and measured: 261 code lines for add and its default navigation, and 34 more for remove. Its recursion over a navigation tree is accepted (recursion/duplicatenode).',
 'Pencilblue-3': 'Read the fix: it changes the current request and a shared route table.',
 'Pencilblue-4': 'Read the fix: deleteForType runs database commands.',
 'Eslint-2': 'Read the fix and measured: 91 code lines (125 with comments) with its helpers. It also needs the list of tokens.',
 'Closure-1': 'Read the fix and measured: 207 code lines with CallSiteOptimizer. It also edits a shared tree.',
 'Closure-2': 'Read the fix and measured: 29 code lines plus 66 for the equivalence helper, before the code for each type. Recursion over extended interfaces is accepted (recursion/interfaces).',
 'Closure-3': 'Read the fix and measured: 142 code lines.',
 'Closure-4': 'Read the fix: it updates the type itself and the shared registry. It has 118 code lines, so size would also hold.',
 'Closure-5': 'Borderline, kept because no other reason fits. Measured: the function is 102 lines with comments but 58 of code, and 77 of code with its small helpers. The author accepted Hessian.js-1 with 81 code lines (90 raw), so by that count this function should have been tried. It is not language: I wrote it with node numbers in place of parent links and 6 cases pass (round3/closure5).',
 'Closure-6': 'Read the fix and measured: 52 code lines plus about 52 for the subtype relation, over 80. They also add to a shared list of mismatches.',
 'Closure-7': 'Read the fix and measured: the visitor class has 64 code lines and the subtype code another 62, 22 and 60.',
}

G, A, N = 'genuine', 'avoidable', 'not a workaround'
L, S = 'language', 'library'
FN = 'Large by definition. '
# id: (faithful notes, [(verdict, kind, cost, why)] for recorded, [(wanted, verdict, kind, cost, why)] for unrecorded)
P = {
 'Hexo-3': ('Own inputs: 10, all as in the source, including special characters in the folder name and other digits.',
  [(G, S, 'small', 'workarounds/regexescape: no export escape in std.regex. The port removes the prefix instead.')], []),
 'Hexo-4': ('Own inputs: 11 for join (.., ./, rooted, trailing slash, no parts), all as Node path.posix.join.',
  [(G, S, 'large', 'round2/pathjoin: std.path.join gives "a/../b" without normalizing and an error for a rooted second part. ' + FN + 'It added two functions, 19 lines.')],
  [('seq.dropLast(1, kept)', G, S, 'small', 'Written slice(0, length(kept) - 1, kept). workarounds/droplast: no such export; round2/patternsuffix: [..front, last] is refused, because .. must come last.')]),
 'Hexo-5': ('Own inputs: 9. Eight agreed at once; for the ninth my expected value was wrong: the source turns foo/index.html into the folder /foo/, so /foo/bar is below it, as the port says.',
  [(G, L, 'small', 'workarounds/defaultparam and variants/Hexo5-default: a default value is refused.')], []),
 'Karma-7': ('Own inputs: 7, with bad digits, a truncated marker and non-ASCII text; all follow the source, with the NaN difference stated.',
  [(A, S, 'small', 'text.cut(tail, exitMarker()) with the pattern Some(("", rest)) says both that the prefix was there and what follows. variants/Karma7-cut passes all 13 tests of the port and workarounds/cut 8 of mine.')], []),
 'Karma-9': ('Own inputs: 7, all as in the source.',
  [(G, S, 'small', 'workarounds/pipeline: check passes and the result is wrong without a word. A pipeline works only with a lambda at each stage (recursion/pipelinelambda), which is not shorter than the fold. The cause is the argument order of std.regex and std.text.')], []),
 'Karma-15': ('Own inputs: 4 sets of patterns with shared paths, order and excluded patterns; all as in the source.',
  [(G, S, 'large', 'workarounds/distinctby: no such export. ' + FN + 'It added one function with a one-line body and no more.'),
   (G, S, 'small', 'workarounds/sortby: a function instead of a list of keys gives "lambda expects 1 arguments, got 0".')], []),
 'Hessian.js-1': ('Own inputs: strings of 1, 2, 3 and 4 byte characters, lengths 31, 32, 1023 and 1024, and the 16th and 17th class; all bytes as in the source.',
  [(A, L, 'small', 'The refusal is real: workarounds/concatbound fails for Bytes when the list has calls in it and the result is bound to a name (round2/concatboundtwo, with two variables, passes). But the name is not needed: seq.concat of the three parts directly in the record passes the tests of the port (variants/Hessian1-concat).'),
   (G, S, 'large', 'workarounds/writebytes: std.bytes only reads integers. ' + FN + 'It added one function of 5 lines, the same as in Hessian.js-5, from the same source file.'),
   (G, S, 'small', 'workarounds/indexof: no such export. seq.find over the indices also works (round3/indexfind) but is not clearer.'),
   (G, S, 'large', 'workarounds/utf16: no such export, and encodeUtf8 has no form for surrogates. ' + FN + 'It added two functions.'),
   (G, S, 'small', 'workarounds/bitand and bitshift: & and >> are refused, and std.math has no function for them. Counted as library, since functions would do.'),
   (G, L, 'small', 'workarounds/byteslit and byteslitif: [] is not accepted as Bytes. bytes.fromSeq([]) works too and is no shorter.')],
  [('collections.keys(encoder.classes)', G, S, 'small', 'Written map(((class, _)) ↦ class, mapEntries(encoder.classes)). workarounds/mapkeysonly: no such export.')]),
 'Hessian.js-5': ('Own inputs: 13 integers at every length boundary and 5 longs, including -2^63 and 2^53 + 1; all as in the source.',
  [(G, S, 'large', 'workarounds/writebytes: std.bytes only reads integers. ' + FN + 'It added one function of 5 lines, the same as in Hessian.js-1.'),
   (G, S, 'small', 'workarounds/bitand and bitshift: refused. quotient rounds toward zero (round3/quotientonly) and ÷ gives a Real (round2/floordiv), which is not exact for 64 bits.'),
   (G, L, 'small', 'workarounds/byteparam and round2/literalbyte: expected Byte, got Int. toByte(0x49) at each call also works.'),
   (A, L, 'small', 'With code: Byte and toByte at the three calls, exactly the wanted line passes all 25 tests of the port (variants/Hessian5-byte).'),
   (G, L, 'large', 'workarounds/bytesrow: Ok([0x01]) cannot be compared with Bytes. ' + FN + 'It added one function, used only in tests. Ok(bytes.fromSeq(map(toByte, [...]))) works in a row (bytesrowconverted) but is long for 25 rows.')], []),
 'Hessian.js-8': ('Own inputs: 4, at both sides of both limits; all as in the source.', [], []),
 'Express-1': ('Own inputs: 2, with repeated methods and empty lists; as in the source.', [], []),
 'Express-2': ('Own inputs: 6, with an empty header, leading space, leading comma and a refused address; all as in the source.', [], []),
 'Express-4': ('Own inputs: 5, with invalid addresses, more than four parts and an empty host; all as in the source.',
  [(G, S, 'large', 'No function in the standard library recognizes an IP address (std.net only resolves and connects). ' + FN + 'It added two functions. One regular expression is possible, but my first try at it accepted "1.2.3.4." (recursion/isipinline).')], []),
 'Shields-2': ('Own inputs: 11 checks of logos, widths, empty labels, empty link lists and data URIs; all as in the source, with the stated differences for numbers.',
  [(G, S, 'large', 'round3/optionlazy: parseReal after trim refuses "", "5." and ".5". ' + FN + 'It added one function of 3 lines, the same in Shields-3. A weak case: blank text as 0 is a rule of JavaScript that few libraries have.'),
   (N, L, 'small', 'A defect of the test command. workarounds/multilinefn: names of the module are unknown inside a literal on several lines in a test block; the same literal works on one line, in a function, and in a table row (round3/multilinetable).')],
  [('⟨label: Some("no, my badge")⟩ for a record whose other fields are None', N, L, 'large', 'Written as a test helper noOverrides() and an update. round2/missingfields: every field must be given. A base value with an update is the ordinary form in typed languages.')]),
 'Shields-3': ('Own inputs: 12 checks of which value wins, empty text, logos for the social style, colors and links; all as in the source, with the stated differences.',
  [(G, S, 'large', 'round3/optionlazy, as in Shields-2. ' + FN + 'One function of 3 lines, repeated from Shields-2. A weak case for the same reason.'),
   (G, S, 'large', 'workarounds/optfilter: no filter in std.option. ' + FN + 'It added three functions. What is copied is the JavaScript rule that empty text counts as missing.'),
   (N, L, 'small', 'workarounds/lambdaparam and lambdaok: a lambda bound to a name is the Tessera form of a local function and is just as long.')],
  [('⟨label: Some("purrs")⟩ for a record whose other fields are None', N, L, 'large', 'Written as test helpers noOverrides() and noData() and updates. round2/missingfields: every field must be given. A base value with an update is the ordinary form in typed languages.')]),
 'Mongoose-3': ('Own inputs: 6 checks of path order, nested paths, arrays with and without pending operations and missing values; all as in the source.',
  [(G, S, 'small', 'workarounds/seqset: seq.set gives an Option. getOr(seq.set(...), minimal) passes the tests (variants/Mongoose3-set) and is about as long. No function replaces or drops the last item, and [..front, last] is refused.')], []),
 'Mongoose-4': ('Own inputs: 2, an empty map and the order of a lean query; as in the source.',
  [(G, L, 'small', 'variants/Mongoose4-getor: the wanted line passes check, and then all tests that reach it fail with "mapFromEntries does not accept Seq Never".'),
   (G, S, 'small', 'workarounds/mapitems: no function gives the values of a map.'),
   (N, L, 'small', 'A defect of the test command, as in Shields-2 (workarounds/multilinefn).')], []),
 'Mongoose-11': ('Own inputs: 8 checks with a schema that contains itself, +path, mixed selections and nested choices; all as in the source.',
  [(G, L, 'large', 'attempt.tes is refused: the recursion goes through a table of schemas and has no smaller argument. ' + FN + 'It added a type and two functions. The recursion is possible with a list of schema names that shrinks at each level (variants/Mongoose11-recursive passes all 15 tests of the port), but that also needs a type and two functions.'),
   (G, L, 'small', 'workarounds/typepat: expected a pattern, got \'type\'; as a parameter it is allowed (typeparam).'),
   (G, S, 'small', 'workarounds/mapitems: no function gives the values of a map.')], []),
 'Pencilblue-5': ('Own inputs: 7, with lone markers, repeated keys, empty values and a second slash; all as in the source.',
  [(G, L, 'large', 'workarounds/emptymaprow and round3/emptymaprowhelper: an empty map in an expected value is refused. ' + FN + 'It added one function of one line, used only in tests.')], []),
 'Eslint-1': ('Own inputs: 3, including Reflect, the name the fix added; as in the source. The upstream test for Reflect is only at the tag Bug-1-test, not at Bug-1-fix, and is not in the port; meta.json does not mention it.', [], []),
 'Eslint-3': ('Own inputs: 6, including two upstream cases that the port does not have; as in the source. The port has all 11 cases of the tag Bug-3-fix. The tag Bug-3-test adds 3, which meta.json does not mention.', [], []),
 'Eslint-4': ('Own inputs: 7, with repeated getters, spread objects, empty names, template keys and numbers; as in the source with the stated differences. meta.json does not say that a report has no object node.',
  [(G, L, 'small', 'workarounds/propertypat: expected a pattern, got \'property\'.'),
   (G, L, 'small', 'workarounds/samename: duplicate binding, because types and cases share one set of names.'),
   (A, L, 'small', 'Only a warning. With Get and Set check succeeds and all 15 tests pass (variants/Eslint4-set), and the type Set still works in the same file (round3/setshadow).')], []),
 'Closure-8': ('Own inputs: 5, with functions, caught errors, unknown names and properties; as in the source.', [], []),
 'Closure-9': ('Own inputs: 5, with backslashes, a repeated ./ and prefixes that are not folders; as in the source.', [], []),
 'Closure-10': ('Own inputs: 19 upstream cases beyond the first 25; all give the upstream answer. meta.json does not say that element access, functions, regular expressions and this have no node type.',
  [(G, L, 'small', 'attempt-1.tes and recursion/functionparam: a function that calls itself cannot take a function. Collecting the leaves first and then testing them works for a simple predicate (round2/leavesthenpredicate), but here the predicate calls mayBeString again and that is refused.'),
   (G, L, 'small', 'attempt-2.tes is refused: the checker does not see that the items of results(n) are parts of n. The port is shorter than the wanted form.')], []),
}

reason = {i: r for r, ids in AUTHOR.items() for i in ids.split()}
assert len(reason) == 43 and set(reason) == set(SKIP)
skips = [{'id': i, 'authorReason': reason[i], 'reason': reason[i], 'why': SKIP[i]} for i in SKIP]
ports, changed = [], []
for d in sorted(p.parent.name for p in (B4 / 'ports').glob('*/meta.json')):
    meta = json.loads((B4 / 'ports' / d / 'meta.json').read_text())
    notes, rec, new = P.pop(d)
    assert len(rec) == len(meta['workarounds']), d
    ws = []
    for m, (v, k, c, why) in zip(meta['workarounds'], rec):
        ws.append({'wanted': m['wanted'], 'recorded': True, 'verdict': v, 'kind': k, 'cost': c, 'why': why})
        if c != m['cost']: changed.append((d, m['wanted'], m['cost'], c))
    ws += [{'wanted': w, 'recorded': False, 'verdict': v, 'kind': k, 'cost': c, 'why': why} for w, v, k, c, why in new]
    ports.append({'id': d, 'faithful': True, 'notes': notes, 'workarounds': ws})
assert not P and len(ports) == 24
(B4 / 'review/review.json').write_text(json.dumps({'skips': skips, 'ports': ports}, ensure_ascii=False, indent=1) + '\n')
allw = [(p['id'], w) for p in ports for w in p['workarounds']]
print('skips', Counter(reason.values()), 'cost changes', changed)
for r in (True, False): print('recorded', r, Counter(w['verdict'] for _, w in allw if w['recorded'] is r))
print(Counter((w['kind'], w['cost']) for _, w in allw if w['verdict'] == G))
print('large', sorted({i for i, w in allw if w['verdict'] == G and w['cost'] == 'large'}))
print('large entries', sum(w['verdict'] == G and w['cost'] == 'large' for _, w in allw))
print('no genuine', [p['id'] for p in ports if not any(w['verdict'] == G for w in p['workarounds'])])

import json, os, re, collections
B='/home/bob/.cache/tessera-ready/b2/'
R=B+'review/'
G,A,N='genuine','avoidable','not a workaround'
L,Y='language','library'

skips={}
def s(log,id,author,reason,why): skips.setdefault(log,[]).append(dict(id=id,authorReason=author,reason=reason,why=why))
def same(log,id,r,why): s(log,id,r,r,why)

b='black-log'
same(b,'black-1','effects','The fix falls back when ProcessPoolExecutor cannot start; the function runs an event loop and a process pool.')
same(b,'black-2','size','Measured 118 lines: generate_ignored_nodes 19, fmt_on 8, contains_fmt_on_at_column 12, first_leaf_column 5, container_of 23, list_comments 34, make_comment 17. It also reads Node.prefix, which is recursive on the first child, but that is a walk down one path and not the main obstacle.')
same(b,'black-3','effects','The fix sets exists=True on a command-line path option. There is no function to port.')
same(b,'black-4','size','Measured 107 lines: maybe_empty_lines 19 and its two helpers about 88, before the properties of Line.')
same(b,'black-5','size','bracket_split_build_line 38, normalize_prefix 16, Line.append 27 and should_explode 18 are already 99 lines, before BracketTracker.')
same(b,'black-7','size','normalize_invisible_parens 62 and maybe_make_parens_invisible_in_atom 26 are 88 lines, plus list_comments 34 and several predicates. The second is recursive, but only into children[1], and both edit a shared tree. Size holds without the recursion.')
same(b,'black-8','size','Same function and helpers as black-5, with a shorter fix.')
same(b,'PySnooper-1','effects','The fix changes the encoding used to open and decode files.')
same(b,'PySnooper-2','effects','Stack frames, sys.settrace and thread-local state.')
same(b,'PySnooper-3','effects','The changed line opens the output file.')
same(b,'ansible-1','effects','Checks for files on disk, inside a function that also talks to servers.')
same(b,'ansible-3','effects','Weakest of the confirmed reasons. The function (58 lines) runs dpkg in one fallback branch; everything else, including the fixed line, is a pure decision on text. With the dpkg output as a parameter it could have been attempted. What would then cost effort is six regular expressions. No recursion.')
same(b,'ansible-4','library','The fixed part calls is_template with a Jinja Environment.')

g='Gson-log'
same(g,'Gson-1','size','Measured about 114 lines: getActualType 57, extractTypeForHierarchy 37, extractRealTypes 11, getIndex 9. RECURSION IS ALSO REQUIRED: getActualType rebuilds a type tree through type arguments, array components and bounds. Under the size limit it would have been a language skip.')
same(g,'Gson-2','effects','The fix is an adapter whose read consumes a JsonReader and whose write uses a JsonWriter.')
same(g,'Gson-3','library','Chooses constructors by Class.isAssignableFrom over the Java collection classes. The function is also about 90 lines.')
same(g,'Gson-4','effects','Changes the state of a reader and a writer that the caller holds.')
same(g,'Gson-5','size','parse alone is over 120 lines, before its helpers and the calendar.')
same(g,'Gson-6','library','Builds adapters by reflection. The fix itself is a null check.')
same(g,'Gson-7','effects','Consumes a token from a shared reader and updates its position.')
same(g,'Gson-9','effects','Writes to a shared writer.')
same(g,'Gson-10','effects','Reads an object field by reflection and writes it to a shared writer.')
same(g,'Gson-11','effects','Consumes a token from a shared reader.')
same(g,'Gson-12','effects','Pops the stack and changes the path of a reader that the caller continues to use. peek calls itself once after a push; that is not recursion over data.')
same(g,'Gson-13','size','peekNumber and isLiteral measure about 126 lines. It also refills a shared buffer.')
same(g,'Gson-15','effects','Checks one condition and then writes to a shared writer.')
same(g,'Gson-16','size','Measured about 150 lines: resolve 82, getGenericSupertype 33, resolveTypeVariable 16, indexOf 8, declaringClassOf 6. RECURSION IS ALSO REQUIRED: resolve rebuilds a type tree while carrying the set of visited variables.')
same(g,'Gson-17','effects','Consumes a token from a shared reader. The date parser it needs is also missing.')
same(g,'Gson-18','size','getSupertype is short, but it returns resolve(getGenericSupertype(...)), so it needs everything in Gson-16, including the RECURSION.')
same(g,'JxPath-1','library','Tests the node type of DOM and JDOM nodes, which the brief gives as an example. If nodes were modelled as records, as this author did for java.lang.Class, the obstacle would be size. No recursion.')
same(g,'JxPath-2','effects','Returns live iterators over an evaluation context.')
same(g,'JxPath-3','effects','Creates objects in the graph of the caller. The recursion through parent.createPath is secondary.')
s(g,'JxPath-4','library','language','RECURSION IS THE REAL OBSTACLE. The fixed stringValue concatenates the text of all descendants, trimming unless an enclosing element has xml:space="preserve". It reads only node kinds, attributes and children, so a variant for the tree is enough (the author modelled java.lang.reflect.Type that way in Gson-14), and the DOM version is about 41 lines. My version with such a variant is refused with "recursive call cycle: stringValue" (scratch/rec/jx4-recursive.tes).')
same(g,'JxPath-6','size','The two equal methods, contains and findMatch are about 100 lines, and stringValue, doubleValue and booleanValue add about 80. Leaving out cursors, as in JxPath-7, brings it to roughly 120. contains calls the two-value equal, which does not go into nested collections, so no recursion.')
same(g,'JxPath-8','language','Reproduced: "recursive call cycle: compute". The fixed compute calls containsMatch, which calls compute on each item.')
same(g,'JxPath-9','size','Same functions as JxPath-6 after another fix. No recursion.')
same(g,'JxPath-10','language','Reproduced. The fix passes whole node sets to the recursive compute of JxPath-8.')
same(g,'JxPath-11','library','Looks up attributes of DOM and JDOM elements by namespace. No recursion.')
same(g,'JxPath-12','library','testNode on DOM nodes. With records for nodes it would be size: testNode and its four helpers measure about 106 lines. No recursion.')
same(g,'JxPath-13','library','Weakly supported. NamespaceResolver itself is about 50 lines of map lookups along a chain of parents, and only the node lookups and createAttribute touch DOM. The recursion follows one parent link, so a sequence of scopes would replace it without loss, as in JxPath-5.')

p='pandas-log'
same(p,'pandas-3','library','to_period and to_timestamp (28 and 27 lines) call the calendar conversions of the index. The fixed line only replaces an assert by a TypeError.')
same(p,'pandas-4','size','_join_multi is 77 lines, before the MultiIndex joins and drops it calls.')
same(p,'pandas-5','size','Same function and same fix as pandas-4.')
same(p,'pandas-6','size','get_grouper is 218 lines.')
same(p,'pandas-7','size','Measured 133 lines: get_indexer 51, _get_fill_indexer_searchsorted 32, _get_nearest_indexer 21, _get_fill_indexer 17, two tolerance helpers 12. get_indexer calls itself after converting types and these functions call each other, but always for one level, not over data.')
same(p,'pandas-8','size','Block.replace is 91 lines before its helpers.')
same(p,'keras-1','library','TensorFlow and Theano graph updates.')
same(p,'keras-3','size','_clone_functional_model is 150 lines. It would also need Keras layers.')
same(p,'keras-4','library','Calls the optimizer of TensorFlow; the fix names one of its arguments.')
same(p,'keras-5','effects','Reads an environment variable, downloads and unpacks files.')
same(p,'keras-7','library','Runs a Keras model. The only pure part is removing the last axis of the result.')
same(p,'keras-8','size','Network.from_config is 155 lines. It reprocesses a queue in a loop, without recursion.')

t='Time-log'
same(t,'Time-2','size','with is 52 lines in the source and the constructor more than 50.')
same(t,'Time-3','library','Each method sets the instant with the add function of a chronology field; the fix skips an amount of 0.')
same(t,'Time-4','size','Same functions as Time-2; the fix changes which constructor is called.')
same(t,'Time-6','library','Needs the Gregorian and Julian calendars and the cutover between them.')
same(t,'Time-7','library','Needs the date parser and a chronology.')
same(t,'Chart-1','library','Collects legend items from the renderer and its plot.')
same(t,'Chart-3','size','createCopy 27, add 68, the bounds helpers about 54 and removeAgedItems 19 give about 168 lines.')
same(t,'Chart-4','library','Works on the axes, renderers and annotations of a plot.')
same(t,'Chart-5','size','addOrUpdate 55, add 50 and indexOf 14 give 119 lines before the bounds helpers.')
same(t,'Chart-6','library','Compares Java2D shapes. The list loop around it is trivial.')
same(t,'Chart-8','library','Needs a calendar with time zones and locales.')
same(t,'Chart-9','size','createCopy by period is 39 lines and calls the createCopy and add of Chart-3.')

ports=collections.OrderedDict()
def port(id,notes,*w,faithful=True):
    notes=notes.replace('Compared','Expected results worked out by hand from the source, then compared',1)
    ports[id]=dict(id=id,faithful=faithful,notes=notes,workarounds=[dict(wanted=a,recorded=r,verdict=v,kind=k,cost=c,why=y) for a,r,v,k,c,y in w])
const='Reproduced: a top-level name without () is a function and using it as data fails with "expected data, got a function with missing arguments". Every use needs ().'
def cst(wanted,test=True): return (wanted,False,G,L,'small',const+(' Only test data here.' if test else ''))

setw='Reproduced: "is not a hashable key", also for variants without payloads. TYPES.md lists the types that can be keys and variants are not among them.'
port('black-6','Compared with the source for {3.3, 3.7}, {3.7, 3.8} and {2.7, 3.8}: same parsers in the same order.',
 ('Set TargetVersion',True,G,L,'small',setw),
 cst('python3 and python2 as constants',False),
 ('type Feature with its cases on several lines',False,G,L,'small','A type body must be on one line; this one is 159 characters. See Gson-14.'))
port('black-9','Compared for {3.8, 2.7} and {3.3}. Small function, nothing left out.',
 ('Set TargetVersion',True,G,L,'small',setw))
port('black-10','Compared for six prefixes, including blank lines before a comment, trailing blank lines and an unfinished last line. The rewrite by lines matches the character loop of the original.',
 ('seq.dropWhileEnd(isBlank, inside)',True,G,Y,'small','No function works from the end. A slightly shorter form is length(seq.dropWhile(..., reverse(inside))), which also passes all tests, but it still needs reverse and a length.'))
port('ansible-2','Compared for numbers against words, 2 against 10, and upper against lower case.',
 ('Numeric(1) < Alpha("a")',True,G,L,'large','Reproduced: "ordering needs numbers, runes, strings or comparable tuples ...; use explicit sort keys". Adds sortKey. The four comparison functions stand for four methods of the original and are not extra.'))
port('ansible-5','Compared for three missing names of mixed case: same message and order.',
 ('a value named spec',True,G,L,'small','Reproduced: "expected a pattern, got \'spec\'". The word is reserved and the documents given do not list reserved words.'),
 cst('argumentsTerms as a constant'))
port('ansible-6','Compared for eight inputs, including 1.0.0rc1, leading zeros, numbers above 64 bits, a number against a word, and a failing requirement before one that would be an error.',
 ('split the version into runs of digits, letters and dots',True,G,Y,'large','No regular expressions and nothing that groups neighboring items. std.parse works on bytes, needs an upper bound for each repetition and would not be shorter. Adds a type and two functions.'),
 ('seq.tryAll(one ↦ meets(version, one), wanted)',True,A,Y,'large','The documented tryFold does it in one line without keepGoing: tryFold((passed, one) ↦ if passed then meets(version, one) else Ok(false), true, wanted). It returns the first Err, and after a false it evaluates nothing more. The whole port passes with it (scratch/exp/a6full.tes, a1.tes). Cost is that of the code as written.'),
 ('seq.find(test, xs)',True,G,Y,'small','Missing. seq.first(filter(test, xs)) is clear, but checks every item.'),
 ('Number(BigInt)',True,G,L,'small','Integers are 64-bit only. Digits as text, compared by length and then by text, add no function.'))
port('Chart-10','Compared for text with all six special characters. The fix is only the call to the escape function, which is included.')
port('Chart-2','Compared for bars with missing values, both flags and both functions. The original also returns null when no low is present, as the port does. Datasets are a variant instead of an interface, which is reported.',
 ('the values inside a sequence of options, and seq.min and seq.max',True,G,Y,'large','Both are missing. Adds the function widen, so large by the definition. A cheaper form passes all tests: sort the values that are present and take the first and last (scratch/exp/c2full.tes). It needs a dummy value in getOr.'),
 cst('xyDataset1 as a constant'))
port('Chart-7','Compared for four periods with ties, negative times and an odd length: all six indexes agree with the source.',
 ('a match with arms as the body of a lambda',True,A,L,'large','The limit is real: "unknown name" for the parameter, reproduced. But no match is needed: if best = None or wins(periods[index], periods[getOr(best, index)]) then Some(index) else best. The whole port passes without the function beats (scratch/exp/c7full.tes). Cost is that of the code as written.'),
 cst('noBounds as a constant',False),
 ('type Bounds on several lines',False,G,L,'small','A type body must be on one line; this one is 149 characters.'))
port('Collections-1','Compared for a map with other types, position 0 and a position beyond the end. The three fields of the original are replaced by Map, so the switch where the bug was is gone. That is reported and the behavior is kept.',
 ('type FlatMapIterator[key, value]',True,G,L,'small','Transparent types take no parameters (reproduced). An opaque one works only with the entries as a sequence of pairs, since a parameter cannot be a map key; it then converts to a map and back (scratch/exp/co3.tes). That is not better than the separate argument.'),
 ('mapFromEntries([]) as a generic argument',True,G,L,'large','Reproduced: "mapFromEntries does not accept Seq Never". Adds the function empty, so large by the definition, although it is one line in the tests. mapRemove(1, mapFromEntries([(1,"10")])) works in the row without a function (scratch/exp/co1.tes).'),
 ('the file as the formatter writes it',True,N,L,'small','The code is what the author wanted. It is a defect of tessera fmt, which I reproduced: it removes the space in Map (Type key) (Type value) and check then refuses the file.'),
 cst('numbers as a constant'),
 ('setValue(...)? in a test',False,G,L,'small','Tests refuse ?: "postfix ? needs an enclosing Result return, got Unit". The test uses getOr with an unrelated fallback.'))
port('Gson-14','Compared for a primitive bound, an array and a wildcard with both bounds. The canonical form of types is left out and reported.',
 ('GenericArray(Type) and lower: Option Type',True,G,L,'large','Reproduced: "unguarded recursive type", also through Option. Every place for one type becomes a sequence that could hold any number, and the check for exactly one moves into patterns.'),
 ('a type named Type',True,G,L,'small','Reproduced for this port. It is inconsistent: f(d: Type) → Type is accepted, but Result Type TypeError is refused.'),
 ('one case per line',True,G,L,'small','Reproduced with three layouts. None is accepted.'),
 cst('object as a constant',False),
 ('supertypeOf(...)? in a test',False,G,L,'small','Tests refuse ?, so four tests use getOr with an unrelated fallback.'))
port('Gson-8','Compared for an enum, an annotation and an abstract class with several flags.',
 ('modifiers & 0x200 ≠ 0',True,G,L,'small','Reproduced: "unexpected \'&\'". Neither the operators, the library nor the list of primitives has bit operations. The two small functions correspond to Modifier.isInterface and isAbstract, so I do not count them as added.'))
port('JxPath-14','Compared for 0.49999999999999994, -2.5, 1e300, a Boolean, blank text and null. The differences for text that Java accepts are reported.',
 ('Real with NaN and infinities',True,G,L,'large','TYPES.md: real operations give finite values. Adds the type Double, the function rounded and cases in parseDouble.'),
 ('floor and ceiling with a Real result',True,G,Y,'large','math.floor returns an Int and fails outside 64 bits, and math.modulo accepts only Int (reproduced). Adds two functions and hasNoFraction.'),
 ('a function that rounds halves up',True,G,Y,'small','math.round sends ties to the even number and has no option.'))
port('JxPath-5','Compared for paths of different depth in both orders, equal paths, an empty path and different roots. The answers agree with the recursive original.',
 ('_ as a parameter of a definition',True,G,L,'small','Reproduced: "expected an identifier".'),
 ('type Same[node] ← Type node × Type node → Bool',True,G,L,'small','I tried it: "type parameters require a public opaque variant".'),
 ('recursion towards the root, as in the original',False,N,L,'small','The recursion follows one parent link. A path as a sequence and a fold is as clear. No cost here.'),
 ('a fold that also gives the previous item',False,G,Y,'small','No indexed fold and no pairs of neighbors, so the fold runs over seq.range and reads shared[i] and shared[i-1].'))
port('JxPath-7','Compared for collections on either side, text that is not a number, and an empty collection. Infinity counts as NaN, so "-Infinity" < 1 is false here and true in Java. That is reported.',
 ('nine assertions in one test',True,G,L,'small','Reproduced: "test graph exceeds its node budget". A limit of the test runner.'),
 ('Number(Real) with NaN',True,G,L,'small','No NaN by design. Option Real and one match add no function or type.'),
 cst('array as a constant'))
port('keras-2','Compared for ties, k = 0 and k larger than the row. The order of ties is fixed here and not in NumPy, which is reported.',
 ('argsort(-row)',False,G,Y,'small','No argsort and no descending sort, and unary minus is refused for a sequence (reproduced), so it is sortBy(0 - row, seq.range(0, length(row))).'))
port('keras-6','Compared for weights with a zero, weights per timestep, and a mask without weights, worked out by hand from the source.',
 ('scores × m ÷ (meanAll(m) + epsilon())',True,A,L,'large','Direct arithmetic on nested sequences is refused, but the documented stack converts them and a matrix is accepted where a Seq (Seq Real) is expected: stack(scores) × stack(m) ÷ (meanAll(m) + epsilon()). The whole port passes without divide and times (scratch/exp/k6.tes). Rows of different length fail, as in the original. Cost is that of the code as written.'),
 ('fn: Option (Type y × Type y → Scores)',True,G,L,'small','Reproduced: "unsupported or unknown scalar type". The None case is left out and reported.'),
 ('a function that returns a function, with a signature',True,G,L,'small','GUIDE.md says that it cannot be written. Without a signature it works (scratch/exp/d9.tes), and binding only fn gives callers the same thing.'),
 cst('epsilon as a constant',False))
port('keras-9','Compared for a list at the end without a section end, a name with several colons, and a section that ends before the list. A sectionEnd beyond the end of the text fails here, where Python shortens the slice; this is not reported.',
 ('replace by a regular expression',True,G,Y,'large','No regular expressions. Adds listLine and inName.'),
 ('text.isSpace(rune)',True,G,Y,'large','Missing. Adds a one-line function, so large by the definition. Inline it is text.trim(f"{rune}") = "" in two places, which passes the tests but is hard to read without a name (scratch/exp/k9inline.tes).'),
 ('text.repeat(" ", count)',True,G,Y,'small','Missing. padStart on empty text does it.'),
 ('slices that stop at the ends of the text',False,A,Y,'small','slice fails for reversed ends, so the port adds math.max twice. seq.take and seq.drop accept text and move the count to the ends; the port passes with them (scratch/exp/k9take.tes).'))
port('pandas-1','Compared for a missing dtype, a time zone dtype, and sparse, masked and byte string dtypes. Reading the dtype of an array is left out and reported; the excluded dtypes, which are the fix, are there.')
port('pandas-2','Compared for one-part keys, a new label on a Series, too many labels and a new row. The fixed _convert_key is ported exactly. Most of the file is a small model of a table, since _get_value and _set_value belong to pandas. Reported.',
 ('Map (Seq Label) Int',True,G,L,'large','Sequences and variants cannot be map keys. Adds the type Cell, and every lookup becomes a filter over all cells.'),
 ('seq.find(cell ↦ cell.at = labels, table.cells)',False,G,Y,'small','Missing, as in ansible-6. Written as a match on filter with the pattern [found, ..].'))
port('pandas-9','Compared for the ends of an interval, a number that is there, a list, and NaT in a number column. Intervals are always open on the left, as in the tests. The code says so, but the list of differences does not.',
 ("days('M', Moment)",True,G,L,'small','Reproduced in a table, a test and a function body: "expected a name, found \')\'". The built-in map accepts a constructor.'),
 ('type Key on several lines',False,G,L,'small','A type body must be on one line; this one is 199 characters.'),
 cst('intervals and numbers as constants'))
port('Time-1','Compared for five pairs of fields, including an unsupported field first and equal units with different ranges. The check of the values by a real chronology is a parameter. Reported.',
 ('validate(built)? on a line of its own',True,G,L,'small','Reproduced: "unexpected" at the next line. It is allowed inside a for body but not in an ordinary body.'),
 ('tryEach(checkOrder, pairs)?',True,A,Y,'small','The documented for does it: for pair in seq.zipShortest(types, seq.drop(1, types)), then checkOrder(pair.0, pair.1)? indented below. All 15 tests pass (scratch/exp/t1for2.tes). A for cannot take the pair apart itself.'),
 ('days as a constant',True,G,L,'small',const+' Only test data here.'))
port('Time-5','Compared for negative months, carries through every clock field, a type with only hours, and a day count that does not fit. The overflow difference for 200,000,000 years is reported.',
 ('type Period ← Map Field Int',True,G,L,'small',setw),
 ('standard as a constant',True,G,L,'small',const))
port('Time-8','Compared for -1:-59, two arguments out of range at once, exactly one day, and one millisecond below zero.',
 ('utc as a constant',True,G,L,'small',const),
 ('f"{hours:02}"',True,G,L,'large','Reproduced: "an interpolation has no format after \':\'; format the value first". Adds the function padded, so large by the definition. padStart(f"{hours}", 2, \'0\') inline is clear and needs no function (scratch/exp/f1.tes), and the original also has a helper for it.'))

# ---- checks
meta={}
for d in sorted(os.listdir(B+'ports')):
    if os.path.exists(f'{B}ports/{d}/meta.json'): meta[d]=json.load(open(f'{B}ports/{d}/meta.json'))
assert set(meta)==set(ports),set(meta)^set(ports)
assert len(ports)==24
for i,m in meta.items():
    rec=[w for w in ports[i]['workarounds'] if w['recorded']]
    assert len(rec)==len(m['workarounds']),(i,len(rec),len(m['workarounds']))
    for a,c in zip(m['workarounds'],rec):
        if a['cost']!=c['cost']: print('cost changed',i,a['wanted'],a['cost'],c['cost'])
allskips=[x for v in skips.values() for x in v]
assert len(allskips)==64 and len({x['id'] for x in allskips})==64,len(allskips)
for l,v in skips.items(): json.dump(v,open(f'{R}parts/skips-{l}.json','w'),ensure_ascii=False,indent=1)
for i,v in ports.items(): json.dump(v,open(f'{R}parts/{i}.json','w'),ensure_ascii=False,indent=1)
json.dump({'skips':allskips,'ports':list(ports.values())},open(R+'review.json','w'),ensure_ascii=False,indent=1)

C=collections.Counter
allw=[(i,w) for i,v in ports.items() for w in v['workarounds']]
print('skips',C((x['authorReason'],x['reason']) for x in allskips))
for rec in (True,False): print('recorded' if rec else 'unrecorded',sum(w['recorded']==rec for _,w in allw),C((w['verdict'],w['kind'],w['cost']) for _,w in allw if w['recorded']==rec))
print('attempts',C(str(a['helped']) for m in meta.values() for a in m['attempts']))

md=['# Independent review of the 24 ports and 64 skips','',
'I read the upstream code after each fix, ran all ports and wrote inputs of my own. `review.json` has every verdict with its reason.','']
md+=['## Counts','','| Skip reason | By the authors | After review |','| --- | --- | --- |']
for r in ('size','effects','library','language'): md.append(f"| {r} | {sum(x['authorReason']==r for x in allskips)} | {sum(x['reason']==r for x in allskips)} |")
md+=['','| Workarounds | Recorded | Found by me |','| --- | --- | --- |']
def n(rec,**k): return sum(w['recorded']==rec and all(w[a]==b for a,b in k.items()) for _,w in allw)
for v in (G,A,N): md.append(f'| {v} | {n(True,verdict=v)} | {n(False,verdict=v)} |')
for k in (Y,L):
    for c in ('small','large'): md.append(f'| genuine, {k}, {c} | {n(True,verdict=G,kind=k,cost=c)} | {n(False,verdict=G,kind=k,cost=c)} |')
md+=['','Cost follows the brief literally and describes the code as written, also for avoidable entries. Four genuine entries are large only because they added a function that a shorter form does without: Chart-2 (range of the present values), Collections-1 (`empty`), Time-8 (`padded`) and keras-9 (`isSpace`).','',
'## Labels I changed','',
'- **JxPath-4, library to language.** The function concatenates the text of a tree. A variant can hold the tree; the recursion is refused.',
'- **ansible-6, `tryAll`: avoidable.** `tryFold` does it in one line.',
'- **Chart-7, match in a lambda: avoidable.** A test for `None` with `getOr` does it in one line.',
'- **keras-6, arithmetic on nested sequences: avoidable.** `stack(scores) × stack(m)` works and the result is accepted as a nested sequence.',
'- **Time-1, `tryEach`: avoidable.** A `for` with `?` in its body does it.',
'- **Collections-1, formatter: not a workaround.** It is a defect of `tessera fmt`, which I reproduced.','',
'No cost label changed.','',
'## Functions that need recursion','',
'| Function | Reason | Without recursion |','| --- | --- | --- |',
'| JxPath-8, JxPath-10 `compute` | language | I wrote it: a list of pairs that expands one level per round until nothing changes. Two more functions, about twice the lines, a fuel number that means nothing, an `Err` arm that cannot happen, and no early exit. Clearly worse. |',
'| JxPath-4 `stringValue` | language (was library) | I wrote it: a list of nodes still to visit, each with its white-space setting. One more type and two more functions, about 20 lines instead of 10, and the same fuel number and dead arm. Clearly worse. |',
'| Gson-1 `getActualType`, Gson-16 and Gson-18 `resolve` | size | Not written. They return a rebuilt tree, so a work list must also hold half-built nodes and put the children back. Much worse than the two above. I would not accept it in review. |',
'| black-7 `maybe_make_parens_invisible_in_atom` | size | Follows one child, so a loop down the path would find the atoms. Rebuilding the changed tree is the harder part. |',
'| black-2 `Node.prefix` | size | Follows the first child only; a loop does it. |',
'| JxPath-13 `NamespaceResolver` | library | Follows one parent; a sequence of scopes does it with no loss. |',
'| JxPath-5 `compareNodePointers` | accepted | Follows one parent; the fold in the port is as clear as the original. |','',
'So recursion along one link costs little, and recursion over a tree or nested collection costs much.','',
'## Faithfulness','',
'All 24 ports pass their own tests, `check --no-lean` reports no failure, and all give the results I worked out by hand from the original source for my own inputs (`scratch/own/`). I could not run the originals, because upstream code is data only. In keras-9 my first expected values were wrong, not the port; I traced those three inputs again line by line. None leaves out the hard part. Some narrow the function, and say so:','',
'- Collections-1 replaces three fields by `Map`, so the switch that had the bug is gone.',
'- pandas-2 is mostly a model of a table around a five-line function.',
'- pandas-1 does not read the dtype of an array.',
'- JxPath-7 and JxPath-14 leave out node pointers and contexts. In JxPath-7 infinity counts as NaN, so `"-Infinity" < 1` differs from Java.','',
'Two differences are not in `meta.json`: keras-9 fails if `sectionEnd` is beyond the text, where Python shortens the slice, and pandas-9 supports only intervals open on the left.','',
'## Error messages that did not help','',
'I reproduced these messages and agree with the authors that they do not help. Some come from my own experiments:','',
'| Message | Real cause | What is wrong with it |','| --- | --- | --- |',
"| `expected at most one 'codec VERSION' line` | a type continued on a second line | Misleading: about something unrelated |",
"| `expected a name, found ')'` | a constructor passed to a function | Misleading: reads as a syntax error, and names nothing |",
"| `unknown name 'IllegalArgument'` | a type with one case needs `()` | Points at the use, not at the declaration |",
"| `unsupported or unknown scalar type 'Type'` | `Type` is reserved | The declaration and some signatures accept it |",
"| `unknown binding p`, `unknown name 'wins'` | a match with arms in a lambda | Blames the parameter |",
"| `expected data, got a function with missing arguments` | `(a, b) ↦` where one pair is passed | Does not mention `((a, b)) ↦` |",
"| `unexpected 'validate'` | a line that is only a call with `?` | Does not mention `_ ←`. In one variant it shows the internal name `tesMod0` |",
"| `mapFromEntries does not accept Seq Never` | an empty map without a type | Does not say that a type is missing or where to put it |",
"| `expected a pattern, got 'spec'` | reserved word | Does not say that it is reserved |",
"| `test graph exceeds its node budget` | too many assertions in one test | No number and no advice to split |",
"| `invalid extent '_'`, `expected Vec ELEMENT LENGTH`, `expected Real, got '[[[...'` | matrix or function parameters of `main` | No line or file. The last does not say which input form is expected |",
"| `lambda expects 2 arguments, got 0` | a function inside `Some` | Does not say that an option cannot hold a function |",
"| `unknown name 'mapLookup'` | missing import | For `last` the same error suggests the import; here it does not |",
"| `expected a symbol after Type` | the formatter removed a space | A defect of the formatter |",'',
"Milder: `unexpected '&'` (Gson-8, twice) points at the right character but does not say that there are no bit operations. `length requires a vector` and `unknown binding sumAxis` (keras-6) I did not reproduce in the same form. Two entries marked as not helpful had no message at all: a logic error in black-10, which is not a language problem, and a wrong result in pandas-2, which I did not reproduce.",'',
'One result needs care: `mean` from `std.stats` on a stacked matrix divides by the number of rows, so `[[1, 2]]` gives 3 and not 1.5, without a warning.','',
'## What I am unsure of','',
'- JxPath-4: the brief names XML as an example of `library`. I changed it because the function needs only the tree, not the library.',
'- ansible-3, JxPath-1, JxPath-12 and JxPath-13: the reasons are defensible, but the first and last could probably have been attempted, and the other two would be `size` if nodes were records.',
'- The four genuine entries that are large only by the literal definition.',
'- Chart-2 could be called avoidable, because sorting works in two lines.',
'- Constants written as `name()` are counted once for each port, also where only tests use them. A stricter reader would drop those.','']
open(R+'review.md','w').write('\n'.join(md))

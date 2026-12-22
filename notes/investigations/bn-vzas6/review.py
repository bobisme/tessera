import json,collections
R='/tmp/opencode/ready/'
S=[
("Jsoup-2","size","size","parseStartTag and parseAttribute alone are about 65 lines, addChildToParent and the stack helpers add about 50, and TokenQueue comes on top. Hidden recursion: addChildToParent calls itself to create missing parents, so recursion would be a second obstacle. Its chain can be found with loopFuel (p/f3.tes)."),
("JacksonCore-1","library","library","The result is a BigDecimal, and Tessera has only Int and Real. The fix itself only turns a parse exception into another message."),
("JacksonCore-2","effects","effects","The number functions move the cursor of a shared reader and load more input. No recursion."),
("JacksonCore-3","effects","effects","The fix sets the starting offsets of a stream parser in its constructor. The arithmetic is trivial, but has no meaning without the parser."),
("luigi-1","effects","effects","HTTP handler. The fix calls the response hook on the right object."),
("luigi-3","library","library","The fix changes the fallback, which is Python's literal_eval. Hidden recursion inside that library: literals nest. The JSON half could use std.json. A hand-written literal parser would need explicit frames, as std.json itself does."),
("luigi-4","effects","effects","Runs SQL on a cursor. The changed test, None or no columns, is pure but trivial."),
("luigi-5","effects","language","No file, process, time or stream is involved. The decorators copy attributes to a Python class and add methods to it at run time, and the fix is about returning that same class. Tessera has no classes or attributes added at run time. Not recursion. Uncertain: 'changes an object that the caller holds' is a looser reading that gives effects."),
("luigi-6","language","language","Confirmed: the function walks a nested value of unknown depth. 'recursive call cycle' for the 17-line attempt. A version with an explicit work stack runs (p/f1.tes), in 36 code lines instead of 10."),
("luigi-7","size","size","add_task is 86 lines without helpers. Hidden recursion: its helper _update_priority calls itself through task dependencies. A worklist version runs (p/f4.tes)."),
("luigi-8","effects","effects","Database query. The fix changes only the SQL text."),
("sanic-2","effects","effects","Starts a network server."),
("sanic-3","size","size","83 lines before the router, URL functions and regular expressions. No recursion."),
("sanic-4","size","size","18 lines, but it needs Sanic.url_for (78 lines) and the properties for scheme, host and port. It calls the method of the same name on another object, so it is not recursive."),
("sanic-5","effects","effects","Weak fit: the fix renames a key in a logging configuration and changes no function. None of the four reasons describes that; effects is the nearest."),
("matplotlib-1","effects","effects","Drawing, with methods of a renderer replaced temporarily."),
("matplotlib-2","size","size","scatter is 70 lines plus an 81-line helper. It also adds to the plot, the reason given for matplotlib-4 and 12."),
("matplotlib-3","size","size","_recache is 12 lines, but it calls one of the marker functions of a class of about 580 lines. It also changes the marker object."),
("matplotlib-4","effects","effects","Adds lines to a plot. The fix changes a default color."),
("matplotlib-5","size","size","scatter is 71 lines before helpers. It also adds to the plot."),
("matplotlib-6","size","size","80 lines, plus at least 120 for the color parser. No recursion: to_rgba_array calls to_rgba, not itself."),
("matplotlib-7","size","size","shade_rgb, hillshade, shade_normals, three blend modes and both HSV conversions are about 150 lines."),
("matplotlib-8","effects","effects","Changes shared axes and runs callbacks. set_xlim calls itself on the other axes, but with emit=False, so only one level deep: a loop over the axes would do."),
("matplotlib-9","effects","effects","Drawing."),
("matplotlib-10","effects","effects","Changes tick and label objects."),
("matplotlib-11","library","library","Needs text measurement from a renderer, and _get_layout alone is 106 lines. Size would also be right."),
("matplotlib-12","effects","effects","Adds to a plot. The part that the fix changed, building line ends from masked arrays, is pure."),
("matplotlib-14","effects","effects","Calls setters on a text object. The fix is about their order."),
("Compress-1","effects","effects","Closes an output stream."),
("Compress-2","effects","effects","Reads a shared input stream."),
("Compress-3","effects","effects","Writes to a stream and tracks its state."),
("Compress-4","effects","effects","Finishes and closes streams."),
("Compress-5","effects","effects","Reads and inflates a shared stream."),
("thefuck-2","effects","effects","Reads PATH and lists directories."),
("thefuck-3","effects","effects","Runs fish --version. The fix also changes how its output is split, which is pure."),
("thefuck-4","effects","effects","Runs fish -ic alias, so the label holds by the letter. But the whole fix is in pure parsing of that output. httpie-1 was accepted by making its file system limit a parameter, so the choice was not consistent. No recursion."),
("httpie-2","effects","effects","Sends an HTTP request."),
]
g,a,n='genuine','avoidable','not a workaround'
L,G='library','language'
s,l='small','large'
P={
"Math-1":(True,"Matches Java on 8 inputs for fromMaxDenominator, including the overflow path of the fix (p/t/Math-1.tes). The 25-case limit left the test of the fix out of port.tes.",[
 (g,G,l,"Stop must return the loop's state type, and there is no recursion. The original is a loop, so a loop with a different result type is what is missing."),
 (g,L,s,"There is no scalar abs, but no function was needed: a chain such as -e < x < e passes all tests (p/ma1chain.tes)."),
 (g,G,s,"No constants. A function without parameters is the documented form."),
 (g,L,s,"floor and division have no form that returns an Option, so the guard is needed. The extra function is not: a match arm can hold the bindings (p/b4.tes)."),
 (g,L,s,"No max of two numbers.")],[]),
"Math-2":(True,"Matches, and gives 49.8212… for the parameters of the upstream test of the fix.",[
 (a,G,s,"The type is a public record, so the test can call getNumericalMean(⟨populationSize: 1500 ∥ …⟩) directly (p/b3.tes). It is true that a test accepts neither ? nor match.")],[]),
"Math-3":(True,"Same order of operations as Java. Matches on a size mismatch, on 1e16 + 1 - 1e16 and on a factor too large to split.",[
 (g,G,l,"Overflow stops the program, and nothing can ask whether it happened."),
 (g,G,s,"A lambda cannot take a tuple apart in its parameters. match as the lambda's body can (p/m3.tes), at the cost of a line."),
 (g,L,s,"No any or all.")],[
 ("drop(1, products)",g,L,s,"slice(1, length(products), products). Jsoup-4 recorded the same gap."),
 ("a ← [-1321008684645961.0÷268435456.0, …] in the test",a,G,s,"The functions extremeA and extremeB are each used once, and the list works as a local name (p/g2.tes).")]),
"Compress-6":(True,"Trivial and correct.",[],[]),
"Compress-7":(True,"Matches for a NUL in the middle, a field that ends past the buffer, bytes above 127 and an offset.",[
 (g,L,s,"No Latin-1 decoder. The conversion is one line."),
 (a,G,s,"std.array.length reaches the built-in under another name and works on Bytes (p/b1.tes, p/c7.tes), though its documentation mentions only vectors. The hiding itself is a language limit."),
 (g,G,s,"Integer literals do not become Byte."),
 (g,G,s,"A call is not allowed in an f-string."),
 (g,L,s,"No repeat or padEnd. Only in a test helper.")],[]),
"Compress-8":(True,"Matches for an offset, two trailing spaces and the digit 8.",[
 (g,G,s,"No byte literals."),
 (g,L,s,"No any or all."),
 (a,G,s,"parseField was not needed: filter(…) = [] tests for all NULs without length. All 15 tests pass in one function (p/c8.tes)."),
 (g,L,s,"The only replace needs an output limit and returns a Result."),
 (g,L,s,"No range or indexed fold, but mapIndexed fits inside the call, so the function numbered was not needed (p/c8.tes)."),
 (g,G,s,"No octal literals."),
 (g,G,s,"A call is not allowed in an f-string.")],[
 ("length(takeWhile(byte ↦ byte = 32, field))",g,L,s,"digitsStart uses foldWhile with Continue and Stop. Jsoup-4 recorded the same gap. Here it fits on one line (p/b5.tes).")]),
"Jsoup-1":(True,"Correct order for two moved texts and a blank one. Reduced: the port returns the parts, and the caller must put them back into the tree. When the element is html, the body nested in it stays old. The author says so.",[
 (g,L,s,"No any or all. text.trim uses a different set of spaces.")],[]),
"Jsoup-3":(True,"Matches on 6 more checks. Reduced: the fix also changed addChildToParent, which is recursive and changes a shared tree. It is about 90 lines with its helpers, so size holds, but the author did not mention the recursion.",[
 (g,L,s,"No any."),
 (g,L,s,"No membership test for a Seq."),
 (g,L,s,"No last."),
 (g,G,s,"A record type must fit on one line.")],[]),
"Jsoup-4":(True,"Matches on empty, unfinished, mixed and too large references.",[
 (g,L,l,"No span or takeWhile. It needs offsets and three slices."),
 (g,L,l,"No parser for other bases: two functions."),
 (g,G,s,"A call is not allowed in an f-string."),
 (g,L,s,"No plain way to join strings."),
 (g,L,s,"split returns a Result even for a literal separator."),
 (g,L,s,"No drop."),
 (g,L,s,"tryFold accepts only Result.")],[]),
"JacksonCore-4":(True,"Matches at 200, at the maximum and at the switch to 25%. Reduced: it computes the new length, not the longer copy. The growth rule is what the fix changed.",[
 (a,G,s,"loopFuel repeats until Stop, within a limit (p/b2.tes). The author's claim that nothing does this is wrong.")],[
 ("maxSegmentLen ← 0x40000",g,G,s,"maxSegmentLen() → Int. Math-1 recorded the same limit.")]),
"JacksonCore-5":(True,"Matches for a sign, empty text, ten and eleven digits, and the largest value.",[],[]),
"JacksonCore-6":(True,"Matches for a sign, empty text, a leading zero and the largest value.",[],[]),
"luigi-2":(True,"Matches.",[],[]),
"luigi-9":(True,"_partition_tasks matches, including a task that failed before a DONE without PENDING. But the fix also changed _depth_first_search, 26 lines and recursive. The port avoids it, and the log mentions recursion only in passing.",[
 (a,L,s,"The original has no intersection here either: it filters the history. The same one-line filter passes all tests (p/l9.tes)."),
 (g,L,s,"There is no set difference, and the original uses one. A one-line filter over the history replaces it without a new function (p/l9.tes).")],[]),
"luigi-10":(True,"Matches in both branches.",[],[]),
"sanic-1":(True,"Matches for a repeated request middleware.",[
 (g,L,s,"No membership test for a Seq.")],[]),
"matplotlib-13":(True,"Matches with a Stop inside and at the end.",[
 (g,G,s,"An if cannot return a record. TYPES.md says so.")],[
 ("filter with the index",a,L,s,"concat(mapIndexed(… then [] else [point])). filter takes a mask, so filter(mapIndexed(…), all) works (p/b7.tes).")]),
"matplotlib-15":(True,"Matches with clipping, values outside the limits, bad limits and inverse.",[
 (g,L,l,"No logarithm. The costliest workaround of all."),
 (g,L,l,"No power function."),
 (g,L,l,"exp works only on arrays."),
 (g,L,l,"No scalar abs. It is used inside ln, so a comparison chain is not enough."),
 (g,L,l,"No scalar sign."),
 (g,L,l,"No clamp, min or max."),
 (g,L,s,"No min or max of a Seq. stats.quantile(xs, 0.0) works (p/g1.tes) but hides the meaning."),
 (g,L,s,"No constant e. Only in tests.")],[
 ("if length(sorted) = 0 then norm else ⟨norm ∥ …⟩",g,G,s,"match length(sorted), because an if cannot return a record. Same limit as matplotlib-13.")]),
"thefuck-1":(True,"Matches for a repeated argument, a last argument and a short script.",[
 (g,L,l,"No regular expressions."),
 (g,L,l,"No endsWith or removeSuffix."),
 (g,L,l,"No replacement of only the first match."),
 (g,G,s,"A call is not allowed in an f-string."),
 (g,L,s,"split returns a Result.")],[
 ("drop(1, pieces)",g,L,s,"slice(1, length(pieces), pieces).")]),
"thefuck-5":(True,"match is correct for hub, another command and an empty script. Reduced: the decorator's expansion of git aliases is left out, as the author says.",[
 (g,G,s,"A function named match breaks every match expression in the file."),
 (n,L,s,"The original function also reads script_parts from its argument. Shell splitting is missing only for the alias expansion, which was left out."),
 (g,L,s,"No membership test for a Seq."),
 (g,L,s,"No text.contains."),
 (g,G,s,"Multiline strings do not work in module files. Only in a test.")],[]),
"thefuck-6":(True,"Matches for the last of two endings on a line, and for no branch.",[
 (g,L,l,"No regular expressions, and no search for the last match."),
 (g,L,s,"replace needs a limit, but it is used once and fits on one line, so no function was needed (p/b8.tes)."),
 (g,L,s,"join needs a limit."),
 (g,L,s,"No findMap."),
 (g,L,s,"split returns a Result.")],[
 ("mapSome(branch ↦ …, existingBranch(output))",g,L,s,"A match with None → None() and Some(branch) → Some(…). There is no map for Option."),
 ("dropLast(1, pieces)",g,L,s,"slice(0, length(pieces) - 1, pieces).")]),
"httpie-1":(True,"Matches for two dots, a leading dot and a dot in a directory.",[
 (g,G,s,"No loop without a limit."),
 (g,L,l,"No path functions for extensions: two functions and a type."),
 (g,G,s,"A call is not allowed in an f-string, but a local name in the match arm works (p/b8.tes), so the port did not need concat. Some test rows use it too."),
 (g,L,s,"No max."),
 (g,L,s,"No range. Only in a test helper.")],[
 ("contains(name, names)",g,L,s,"containsKey(name, setFromItems(names)) in a test helper. No membership test for a Seq.")]),
"httpie-3":(True,"Matches for prefixes in other cases, an agent that only resembles HTTPie, and Contents.",[
 (g,L,l,"No startsWith."),
 (g,L,s,"No any.")],[
 ("map((name, value) ↦ (name, Some(encodeUtf8(value))), request)",g,G,s,"header ↦ (header.0, Some(encodeUtf8(header.1))) in a test helper. Math-3 recorded the same limit.")]),
"httpie-4":(True,"Matches for two @ signs, a port, a second ? and a fragment.",[
 (g,L,l,"No URL functions: a type and a function."),
 (g,L,l,"No split at the first match."),
 (g,G,s,"{header.0} is refused, but match as the lambda's body takes the pair apart, so no function was needed (p/h4.tes)."),
 (g,L,s,"No any."),
 (g,L,s,"No last."),
 (g,L,s,"split returns a Result.")],[
 ("mapKeys(request.headers)",g,L,s,"map(entry ↦ entry.0, mapEntries(request.headers)).")]),
}
out={"skips":[dict(zip(("id","authorReason","reason","why"),x)) for x in S],"ports":[]}
ch=[];c=collections.Counter();ac=collections.Counter()
for i,(ok,notes,rec,un) in P.items():
    m=json.load(open(R+i+'/meta.json'))['workarounds']; assert len(m)==len(rec),(i,len(m),len(rec))
    w=[]
    for x,(v,k,co,why) in zip(m,rec):
        w.append(dict(wanted=x['wanted'],recorded=True,verdict=v,kind=k,cost=co,why=why)); ac[x['cost']]+=1
        if x['cost']!=co or v!=g: ch.append((i,x['wanted'],x['cost'],co,v))
    for wa,v,k,co,why in un: w.append(dict(wanted=wa,recorded=False,verdict=v,kind=k,cost=co,why=why))
    for x in w: c[(x['recorded'],x['verdict'],x['kind'],x['cost'])]+=1
    out['ports'].append(dict(id=i,faithful=ok,notes=notes,workarounds=w))
json.dump(out,open('review.json','w'),ensure_ascii=False,indent=1)
print(len(S),collections.Counter(x[1] for x in S),collections.Counter(x[2] for x in S)); print(len(P),ac)
for k,v in sorted(c.items(),key=str): print(k,v)
for x in ch: print(x)
pg=[p['id'] for p in out['ports'] if any(w['verdict']==g and w['cost']==l for w in p['workarounds'])]; print('ports with genuine large',len(pg),pg)
print('ports with no genuine',[p['id'] for p in out['ports'] if not any(w['verdict']==g for w in p['workarounds'])])

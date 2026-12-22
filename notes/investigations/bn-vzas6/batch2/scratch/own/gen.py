P='/home/bob/.cache/tessera-ready/b2/ports/'
own={
'ansible-2':'''assert lessThan(Numeric(2), Numeric(10))
  assert lessThan(Numeric(99), Alpha("0"))
  assert not(greaterThan(Alpha("-"), Alpha("a")))
  assert greaterOrEqual(Alpha("a"), Numeric(5))
  assert lessThan(Alpha("Z"), Alpha("a"))''',
'ansible-5':'''spec1 ← Some(mapFromEntries([("zeta",⟨required:true⟩),("Alpha",⟨required:true⟩),("beta",⟨required:true⟩),("x",⟨required:false⟩)]))
  assert checkRequiredArguments(spec1, mapFromEntries([("beta","1")])) = Err("missing required arguments: Alpha, zeta")''',
'ansible-6':'''assert meetsRequirements("n.c", "1.10.0", ">1.9.9,<2", None()) = Ok(⟨meets: true ∥ warnings: []⟩)
  assert meetsRequirements("n.c", "1.0.0rc1", ">=1.0.0", None()) = Ok(⟨meets: true ∥ warnings: []⟩)
  assert meetsRequirements("n.c", "1.0a", "1.0.1", None()) = Err(MixedParts)
  assert meetsRequirements("n.c", "1.0.0", "<1,!=1.a", None()) = Ok(⟨meets: false ∥ warnings: []⟩)
  assert meetsRequirements("n.c", "1.0.0", "*,=1.0.0", Some("p")) = Ok(⟨meets: true ∥ warnings: []⟩)
  assert meetsRequirements("n.c", "01.0", "1.0", None()) = Ok(⟨meets: true ∥ warnings: []⟩)
  assert compareVersions("1.0-beta", "1.0-alpha") = Ok(1)
  assert compareVersions("1.99999999999999999999", "1.100000000000000000000") = Ok(-1)''',
'black-10':'''assert partiallyConsumePrefix("    # a\\n\\n  \\n  # b\\n    # c\\n", 4) = ("    # a\\n", "\\n  \\n  # b\\n    # c\\n")
  assert partiallyConsumePrefix("", 4) = ("", "")
  assert partiallyConsumePrefix("    # a\\n\\n\\n    ", 4) = ("    # a\\n", "\\n\\n    ")
  assert partiallyConsumePrefix("\\n    # a\\n", 4) = ("\\n    # a\\n", "")
  assert partiallyConsumePrefix("# x", 4) = ("", "# x")''',
'black-6':'''assert getParserConfigs([PY33,PY37]) = python3()
  assert getParserConfigs([PY38,PY37]) = [⟨grammar:NoPrintStatementNoExecStatement∥asyncIsReservedKeyword:true⟩]
  assert getParserConfigs([PY27,PY38]) = python3()''',
'black-9':'''assert getGrammars([PY38,PY27]) = [NoPrintStatement,PythonGrammar]
  assert getGrammars([PY33]) = [NoPrintStatementNoExecStatement,NoPrintStatement]''',
'Chart-10':'''assert generateToolTipFragment("<a href='x'>&\\\\") = " title=\\"&lt;a href=&#39;x&#39;&gt;&amp;&#092;\\" alt=\\"\\""''',
'Chart-2':'''bar1 ← ⟨x: Some(4.0) ∥ y: Some(7.0) ∥ low: Some(5.0) ∥ high: Some(9.0)⟩
  bar2 ← ⟨x: Some(2.0) ∥ y: None ∥ low: Some(6.0) ∥ high: Some(12.0)⟩
  bar3 ← ⟨x: None ∥ y: Some(8.0) ∥ low: None ∥ high: Some(20.0)⟩
  assert iterateRangeBounds(Bars([[bar1],[bar2]]), true) = Ok(span(5.0, 12.0))
  assert iterateRangeBounds(Bars([[bar1,bar2,bar3]]), false) = Ok(span(7.0, 8.0))
  assert iterateRangeBounds(Bars([[bar3]]), true) = Ok(None)
  assert iterateDomainBounds(Bars([[bar1,bar2,bar3]]), true) = span(2.0, 4.0)''',
'Chart-7':'''ps ← [⟨start:0∥end:3⟩,⟨start:-5∥end:8⟩,⟨start:1∥end:1⟩,⟨start:-5∥end:9⟩]
  b ← fold((s, i) ↦ updateBounds(ps, s, i), noBounds(), [0,1,2,3])
  assert b = ⟨minStart: Some(1) ∥ maxStart: Some(2) ∥ minMiddle: Some(0) ∥ maxMiddle: Some(3) ∥ minEnd: Some(2) ∥ maxEnd: Some(3)⟩''',
'Collections-1':'''two ← mapFromEntries([("a",1),("b",2)])
  assert setValue(two, after(2), 9) = Ok((2, mapFromEntries([("a",1),("b",9)])))
  assert setValue(two, after(0), 9) = Err(IllegalState("Invalid map index"))
  assert setValue(two, after(3), 9) = Err(IllegalState("Invalid map index"))''',
'Gson-14':'''int ← Class(⟨name: "int" ∥ primitive: true⟩)
  assert subtypeOf(int) = Err(IllegalArgument())
  assert supertypeOf(int) = Err(IllegalArgument())
  assert supertypeOf(GenericArray([number()])) = Ok(Wildcard(⟨upper: [object()] ∥ lower: [GenericArray([number()])]⟩))
  assert subtypeOf(Wildcard(⟨upper: [object()] ∥ lower: [number()]⟩)) = Ok(Wildcard(⟨upper: [object()] ∥ lower: []⟩))''',
'Gson-8':'''assert assertInstantiable(⟨name: "E" ∥ modifiers: 0x4011⟩) = Ok(())
  assert assertInstantiable(⟨name: "A" ∥ modifiers: 0x2608⟩) = Err(UnsupportedOperation("Interface can't be instantiated! Interface name: A"))
  assert assertInstantiable(⟨name: "B" ∥ modifiers: 0x401⟩) = Err(UnsupportedOperation("Abstract class can't be instantiated! Class name: B"))''',
'JxPath-14':'''assert functionRound(number(0.49999999999999994)) = Finite(0.0)
  assert functionRound(number(-2.5)) = Finite(-2.0)
  assert functionRound(number(1e300)) = Finite(9223372036854775807.0)
  assert functionFloor(number(1e300)) = Finite(1e300)
  assert functionCeiling(Boolean(false)) = Finite(1.0)
  assert functionFloor(Text(" 2.7 ")) = Finite(2.0)
  assert functionFloor(Text(" ")) = NaN
  assert functionFloor(Null) = Finite(0.0)''',
'JxPath-5':'''assert compared([step("/",0),step("a",1),step("z",0)], [step("/",0),step("b",0)]) = -1
  assert compared([step("/",0),step("b",0)], [step("/",0),step("a",1),step("z",0)]) = 1
  assert compared([step("/",0),step("a",0)], [step("/",0),step("a",0)]) = 0
  assert compared([], [step("/",0)]) = -1
  assert compared([step("x",0),step("a",3)], [step("y",0),step("a",1)]) = 2''',
'JxPath-7':'''assert lessThan(number(1), Collection([number(2)])) = false
  assert greaterThan(number(1), Collection([number(2)])) = true
  assert lessThan(Collection([number(5),Text("1")]), Collection([number(2)])) = true''',
'JxPath-7b':'''assert greaterThan(Text("abc"), number(1)) = true
  assert lessThanOrEqual(Text("abc"), Text("abc")) = false
  assert greaterThan(Collection([]), number(0)) = false''',
'keras-2':'''assert inTopK([[1.0,3.0,2.0,3.0]], [3], 1) = [false]
  assert inTopK([[1.0,3.0,2.0,3.0]], [3], 2) = [true]
  assert inTopK([[1.0,3.0]], [0], 5) = [true]
  assert inTopK([[1.0,3.0]], [0], 0) = [false]''',
'keras-6':'''identity ← (a, b) ↦ b
  s ← [[1.0,2.0],[3.0,4.0]]
  assertNear(weightedMaskedObjective(identity, s, s, Some(PerSample([2.0,0.0])), None()), 3.0, 0.0, 1e-12)
  assertNear(weightedMaskedObjective(identity, s, s, Some(PerStep([[1.0,0.0],[0.0,2.0]])), None()), 4.5, 0.0, 1e-12)
  assertNear(weightedMaskedObjective(identity, s, s, None(), Some([[1.0,1.0],[1.0,0.0]])), 1.5 ÷ 0.7500001, 0.0, 1e-12)''',
'keras-9':'''assert processListBlock("T\\n        a: b\\n    x\\n", 2, None(), 4, "$M$") = ("T\\n$M$\\n", "- __a__: b\\nx")
  assert processListBlock("    a:b:c d:e\\n     z:y", 0, Some(23), 0, "M").1 = "- __a:b__:c d:e\\n z:y"
  assert processListBlock("    f(x): y\\n    - q\\n   t\\n\\nrest", 0, Some(10), 0, "M") = ("    f(x): y\\n    - q\\n   t\\n\\nrest", "f(x): y\\n- q\\n   ")''',
'pandas-1':'''assert isStringDtype(None) = false
  assert isStringDtype(Some(DatetimeTz)) = false
  assert isStringDtype(Some(Sparse('O'))) = true
  assert isStringDtype(Some(Numpy('S'))) = true
  assert isStringDtype(Some(Masked('i'))) = false''',
'pandas-2':'''assert convertKey(1, [Number(1)]) = [Number(1)]
  assert convertKey(2, [Number(1),Text("a")]) = [Number(1),Text("a")]
  assert setAt(series(labelled(1, 2), labelled(3, 4)), Number(7), 9) = Ok(⟨ndim: 1 ∥ cells: [⟨at:[labelled(1,2)]∥value:1⟩,⟨at:[labelled(3,4)]∥value:2⟩,⟨at:[Number(7)]∥value:9⟩]⟩)
  assert setAt(frame(Number(1), Number(2)), Tuple([Number(1),Text("a"),Text("b")]), 9) = Err(NotEnoughIndexers)
  assert setThenGet(frame(Number(1), Number(2)), inColumn(Number(5), "a"), 8) = Ok(8)''',
'pandas-9':'''assert contains(numbers(), Number(2.0)) = Ok(true)
  assert contains(intervals(), Number(0.0)) = Ok(false)
  assert contains(intervals(), Number(2.0)) = Ok(true)
  assert contains(numbers(), KeyList([Nan])) = Err("unhashable type: 'list'")
  assert contains(numbers(), NaT) = Ok(false)''',
'Time-1':'''assert checkOrder(yearOfEra(), dayOfWeek()) = Ok(())
  assert checkOrder(dayOfMonth(), dayOfWeek()) = Ok(())
  assert checkOrder(dayOfWeek(), dayOfYear()) = Err("Types array must be in order largest-smallest: dayOfWeek < dayOfYear")
  assert checkOrder(year(), yearOfEra()) = Ok(())
  assert checkOrder(era(), hourOfDay()) = Ok(())''',
'Time-5':'''assert normalized([0,-13,0,0,49,61,61,1001], standard()) = Ok([-1,-1,0,2,2,2,2,1])
  assert normalized([0,0,0,1,1,0,0,0], [Hours]) = Ok([25])
  assert normalized([0,0,0,0,0,0,0,5], [Hours]) = Ok([0])
  assert normalized([0,1,2147483647,0,0,0,0,0], [Days]) = Err(TooLarge(15032385529))''',
'Time-8':'''assert forOffsetHoursMinutes(-1, -59) = Ok(⟨id: "-01:59" ∥ offset: -7_140_000⟩)
  assert forOffsetHoursMinutes(-24, 60) = Err("Hours out of range: -24")
  assert forOffsetMillis(86_400_000) = Err("Millis out of range: 86400000")
  assert forOffsetMillis(-1) = Ok(⟨id: "-00:00:00.001" ∥ offset: -1⟩)''',
}
import collections
g=collections.defaultdict(str)
for k,v in own.items(): g[k.rstrip('b') if k=='JxPath-7b' else k]+=f'\ntest "own input {k}"\n  {v}\n'
for k,v in g.items(): open(k+'.tes','w').write(open(P+k+'/port.tes').read().rstrip('\n')+'\n'+v)

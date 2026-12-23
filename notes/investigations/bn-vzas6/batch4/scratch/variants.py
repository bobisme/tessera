# Copies of ports with the author's workaround replaced by another form; runs check and the port's own tests.
import subprocess
from pathlib import Path
B4 = Path('/home/bob/.cache/tessera-ready/b4')
T = str(B4 / 'bin/tessera')
OUT = B4 / 'review/scratch/programs/variants'
OUT.mkdir(parents=True)
V = {
 'Hessian1-concat': ('Hessian.js-1', [(
  '''    definition ← seq.append(encodeUtf8("C"), writeString(name))
    (⟨written: seq.append(encoder.written, definition) ∥''',
  '''    (⟨written: seq.concat([encoder.written, encodeUtf8("C"), writeString(name)]) ∥''')]),
 'Hessian5-byte': ('Hessian.js-5', [
  ('tagged(code: Int,', 'tagged(code: Byte,'),
  ('seq.append(bigEndian(1, code), bigEndian(width, val))', 'seq.concat([bytes.fromSeq([code]), bigEndian(width, val)])'),
  ('tagged(0x49,', 'tagged(toByte(0x49),'), ('tagged(0x59,', 'tagged(toByte(0x59),'), ('tagged(0x4c,', 'tagged(toByte(0x4c),')]),
 'Karma7-cut': ('Karma-7', [(
  '''    match (text.startsWith(tail, exitMarker()), toRunes(text.removePrefix(tail, exitMarker())))
      (true, [ran,code]) →''',
  '''    match mapSome(((before, after)) ↦ (before, toRunes(after)), text.cut(tail, exitMarker()))
      Some(("", [ran,code])) →'''), ('use std.option (toOption)', 'use std.option (mapSome, toOption)')]),
 'Eslint4-set': ('Eslint-4', [('Init | Getter | Setter', 'Init | Get | Set'), ('≠ Setter', '≠ Set'), ('≠ Getter', '≠ Get'),
  ('member(Getter,', 'member(Get,'), ('member(Setter,', 'member(Set,')]),
 'Karma9-names': ('Karma-9', [(
  '''  special ← ["/[^/]*[*].*$","/[^/]*[!+][(].*$","/[^/]*[)][?].*$"]
  base ← fold((path, part) ↦ regex.replace(path, part, ""), pattern, special)''',
  '''  drop ← part ↦ (path ↦ regex.replace(path, part, ""))
  base ← pattern → drop("/[^/]*[*].*$") → drop("/[^/]*[!+][(].*$") → drop("/[^/]*[)][?].*$")''')]),
 'Mongoose3-set': ('Mongoose-3', [('seq.append(slice(0, length(minimal) - 1, minimal), [setWhole(top)])',
  'getOr(seq.set(length(minimal) - 1, setWhole(top), minimal), minimal)')]),
 'Mongoose11-recursive': ('Mongoose-11', [
  ('type Walk ← ⟨seen: Seq String ∥ waiting: Seq SchemaType ∥ done: Seq SchemaType⟩', 'type Walk ← ⟨seen: Seq String ∥ done: Seq SchemaType⟩'),
  ('''  steps ← sum(map(((_, types)) ↦ length(types), mapEntries(schemas)))
  start ← ⟨seen: [model] ∥ waiting: mapGet(model, schemas) ∥ done: []⟩
  iterate(walk ↦ nextPath(schemas, walk), steps, start).done
''', '''  names ← map(((name, _)) ↦ name, mapEntries(schemas))
  enter(schemas, names, ⟨seen: [] ∥ done: []⟩, model, "").done
'''),
  ('''nextPath(schemas: Schemas, walk: Walk) → Walk ← match walk.waiting
  [] → walk
  [item,..rest] →
    done ← seq.append(walk.done, [item])
    match item.schema
      Some(name) if not(seq.contains(name, walk.seen)) →
        inner ← map(sub ↦ ⟨sub ∥ path: f"{item.path}.{sub.path}"⟩, mapGet(name, schemas))
        ⟨seen: seq.append(walk.seen, [name]) ∥ waiting: seq.append(inner, rest) ∥ done: done⟩
      _ → ⟨walk ∥ waiting: rest ∥ done: done⟩
''', '''# `depth` has one item for each schema, so that the recursion has a smaller argument.
enter(schemas: Schemas, depth: Seq String, walk: Walk, model: String, prefix: String) → Walk ← match depth
  [_, ..deeper] if not(seq.contains(model, walk.seen)) →
    start ← ⟨walk ∥ seen: seq.append(walk.seen, [model])⟩
    fold((all, item) ↦ visit(schemas, deeper, all, ⟨item ∥ path: f"{prefix}{item.path}"⟩), start, mapGet(model, schemas))
  _ → walk

visit(schemas: Schemas, depth: Seq String, walk: Walk, item: SchemaType) → Walk ←
  found ← ⟨walk ∥ done: seq.append(walk.done, [item])⟩
  match item.schema
    Some(name) → enter(schemas, depth, found, name, f"{item.path}.")
    None → found
''')]),
}
for name, (port, subs) in V.items():
    s = (B4 / 'ports' / port / 'port.tes').read_text()
    for a, b in subs:
        assert a in s, (name, a)
        s = s.replace(a, b)
    f = OUT / f'{name}.tes'
    f.write_text(s)
    print('###', name)
    for cmd in (['check', str(f), '--no-lean'], ['test', str(f)]):
        r = subprocess.run([T, *cmd], capture_output=True, text=True, stdin=subprocess.DEVNULL)
        ls = [l for l in (r.stdout + r.stderr).replace(str(OUT) + '/', '').splitlines()
              if l.strip() and 'PASS' not in l and 'no proof' not in l and 'structural' not in l and 'any function' not in l]
        print(f'[{cmd[0]} {r.returncode}]', *(l[:300] for l in ls[:7]), sep='\n  ')

import pathlib
h = pathlib.Path(__file__).resolve().parent
r = h.parent.parent / "ports"
def sub(i, pairs, name):
    s = (r / i / "port.tes").read_text()
    for a, b in pairs:
        assert a in s, (i, a)
        s = s.replace(a, b)
    (h / "f" / name).write_text(s)
sub("Cli-2", [("long ← seq.concat(map(option ↦ longEntry(option), options))",
               "long ← map(option ↦ (getOr(option.longOpt, \"\"), option), filter(option ↦ option.longOpt ≠ None(), options))"),
              ('longEntry(option: CliOption) → Seq (String, CliOption) ←\n  match option.longOpt\n    Some(name) → [(name,option)]\n    None → []\n', "")], "alt_cli2.tes")
sub("Csv-6", [("fold((all, (name, col)) ↦ putValue(all, name, seq.get(col, record.values)), target, mapEntries(mapping))",
               "fold((all, (name, col)) ↦ if col < length(record.values) then mapInsert(name, record.values[col], all) else all, target, mapEntries(mapping))"),
              ("putValue(target: Map String (Option String), name: String, value: Option (Option String)) → Map String (Option String) ←\n  match value\n    Some(present) → target → mapInsert(name, present)\n    None → target\n", ""),
              ("use std.seq as seq\n", "")], "alt_csv6.tes")

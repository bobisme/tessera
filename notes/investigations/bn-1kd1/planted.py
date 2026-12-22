"""Lay out the planted bugs as pairs: the ordinary tests are appended to both versions."""
import json, os
S = "/home/bob/src/tessera/.maw/workspaces/real-bugs/notes/investigations/bn-35wq/"
for b in json.load(open(S + "bugs/bugs.json")):
    m = b["id"].rsplit("-", 1)[0]
    if not os.path.exists(f"/tmp/opencode/planted/{m}.tes"):
        print("no tests for", b["id"]); continue
    original = open(f"{S}modules/{m}.tes").read(); tested = open(f"/tmp/opencode/planted/{m}.tes").read()
    assert tested.startswith(original.rstrip("\n")), m
    tests = tested[len(original.rstrip("\n")):]
    d = f"/tmp/opencode/pairs/{b['id']}"; os.makedirs(d, exist_ok=True)
    open(d + "/fixed.tes", "w").write(tested)
    open(d + "/buggy.tes", "w").write(open(f"{S}bugs/{b['id']}.tes").read().rstrip("\n") + tests)
print(len(os.listdir("/tmp/opencode/pairs")))

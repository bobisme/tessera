"""Split a probe file (### name [| json input]) into programs under scratch/w and run check, then run."""
import pathlib, re, subprocess, sys
here = pathlib.Path(__file__).resolve().parent
T = str(here.parent.parent / "bin" / "tessera")
out = here / "w"
out.mkdir(exist_ok=True)
src = (here / sys.argv[1]).read_text()
for part in re.split(r"(?m)^### ", src)[1:]:
    head, body = part.split("\n", 1)
    name, _, inp = head.partition("|")
    name, inp = name.strip(), inp.strip()
    assert re.fullmatch(r"[a-z0-9_]+", name)
    f = out / (name + ".tes")
    f.write_text(body.rstrip() + "\n")
    print("---", name)
    for cmd in (["check", str(f), "--no-lean"], ["test", str(f)] if "\ntest " in "\n" + body else ["run", str(f)]):
        r = subprocess.run([T, *cmd], input=inp, text=True, capture_output=True, timeout=120)
        lines = (r.stdout + r.stderr).strip().replace(str(out) + "/", "").splitlines()
        print("  ", cmd[0], r.returncode, " / ".join(lines[:5])[:600])

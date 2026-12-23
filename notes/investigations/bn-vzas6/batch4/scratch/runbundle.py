# usage: runbundle.py BUNDLE NAME
# Splits BUNDLE at lines "=== id" into programs/NAME/id.tes (a new directory), then runs check and test on each.
import re, subprocess, sys
from pathlib import Path
ROOT = Path('/home/bob/.cache/tessera-ready/b4/review/scratch/programs')
T = '/home/bob/.cache/tessera-ready/b4/bin/tessera'
bundle, name = sys.argv[1:]
assert re.fullmatch(r'[\w-]+', name)
out = ROOT / name
out.mkdir(parents=True)  # fails if it exists: nothing is overwritten
parts = re.split(r'(?m)^=== ([\w-]+)\n', Path(bundle).read_text())
for ident, body in zip(parts[1::2], parts[2::2]):
    f = out / f'{ident}.tes'
    with open(f, 'x') as h:
        h.write(body)
    print(f'### {ident}')
    for cmd in (['check', str(f), '--no-lean'], ['test', str(f)]):
        r = subprocess.run([T, *cmd], capture_output=True, text=True, stdin=subprocess.DEVNULL)
        lines = [l for l in (r.stdout + r.stderr).replace(str(out) + '/', '').splitlines() if l.strip()]
        print(f'[{cmd[0]} {r.returncode}]', *(l[:330] for l in lines[:9]), sep='\n  ')

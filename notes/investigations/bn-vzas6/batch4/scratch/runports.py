# usage: runports.py BUNDLE NAME
# For each "=== PortId" section: port.tes followed by my tests, in programs/NAME/PortId.tes (a new directory).
import re, subprocess, sys
from pathlib import Path
B4 = Path('/home/bob/.cache/tessera-ready/b4')
T = str(B4 / 'bin/tessera')
bundle, name = sys.argv[1:]
assert re.fullmatch(r'[\w-]+', name)
out = B4 / 'review/scratch/programs' / name
out.mkdir(parents=True)
parts = re.split(r'(?m)^=== ([\w.-]+)\n', Path(bundle).read_text())
for ident, body in zip(parts[1::2], parts[2::2]):
    f = out / f'{ident}.tes'
    with open(f, 'x') as h:
        h.write((B4 / 'ports' / ident / 'port.tes').read_text() + '\n' + body)
    r = subprocess.run([T, 'test', str(f)], capture_output=True, text=True, stdin=subprocess.DEVNULL)
    lines = (r.stdout + r.stderr).replace(str(out) + '/', '').splitlines()
    print(f'### {ident}')
    print(*('  ' + l[:500] for l in lines if not l.startswith('PASS')), sep='\n')

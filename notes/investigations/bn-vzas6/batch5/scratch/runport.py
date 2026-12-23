"""Run a function of a Tessera port on JSON arguments, by a copy with a main."""
import subprocess, json, pathlib, tempfile
B=pathlib.Path('/home/bob/.cache/tessera-ready/b5'); T=str(B/'bin/tessera')
def run(port, main, args):
    d=tempfile.mkdtemp(dir=B/'review/scratch/t')
    p=pathlib.Path(d)/'m.tes'
    src=(B/'ports'/port/'port.tes').read_text() if '/' not in port else pathlib.Path(port).read_text()
    p.write_text(src+'\n\n'+main+'\n')
    r=subprocess.run([T,'run',str(p),'--only','mainX','-'],input=json.dumps(args),capture_output=True,text=True)
    return r.stdout.strip() or 'ERR '+r.stderr.strip()

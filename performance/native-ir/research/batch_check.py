"""Check a fresh build per request and artifact independence after exit."""
import os
from pathlib import Path
import subprocess as sp
import tempfile
import sys
sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
from check import COMPILER, SOURCES, result

with tempfile.TemporaryDirectory(dir="target") as d:
    tmp=Path(d)
    source=tmp/"same.tes"
    for linker in ("system","mold"):
        env=os.environ.copy()
        if linker=="mold":
            env["TRIAL_MOLD"]="1"
        outputs=[]
        with sp.Popen([COMPILER,"--batch"],text=True,stdin=sp.PIPE,stdout=sp.PIPE,env=env) as p:
            for i,(mode,name,n,expected) in enumerate([
                ("clif","sum",3,6),("llvm","squares",3,14),("clif","sum",2,3),
                ("clif","sum",-1,None),("llvm","sum",0,0)]):
                source.write_text(SOURCES[name].read_text())
                out=tmp/f"{linker}{i}"
                print(mode,source,out,f"n={n}",sep="\t",file=p.stdin,flush=True)
                reply=p.stdout.readline().strip()
                if expected is None:
                    assert reply=="error" and not out.exists()
                else:
                    assert reply=="ok"
                    outputs.append((out,n,expected))
            p.stdin.close()
            assert p.wait(timeout=10)==0
        for out,n,expected in outputs:
            data=" ".join(str(x+1) for x in range(n))
            assert result(0,sp.check_output([out],input=data,text=True).strip(),"")==expected
    print("8 independent outputs and 2 rejected requests across two linker configurations")

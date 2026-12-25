"""Pinned process measurements; all reported times are nanoseconds."""
import csv
import os
from pathlib import Path
from random import Random
import subprocess as sp
import sys
import tempfile
from check import COMPILER, TESS, SOURCES, stock_args, payload, result


def workloads():
    rng = Random(7463)
    x = [rng.randrange(-100,101) for _ in range(65536)]
    y = x[::-1]
    for name, expected in [
            ("sum",sum(x)), ("squares",sum(i*i for i in x)),
            ("energy",sum(i*i for i in x)), ("filter",sum(i for i in x if i>0)),
            ("fused",sum((i+3)*(i-2) for i in x)),
            ("dot",sum(a*b for a,b in zip(x,y)))]:
        yield name,"n=65536",x+y if name=="dot" else x,expected
    n = 64
    yield "matmul","m=64,k=64,n=64",x[:n*n]+y[:n*n],[
        [sum(x[i*n+k]*y[k*n+j] for k in range(n)) for j in range(n)] for i in range(n)]
    yield "branch","",[47,5],42**2
    yield "text","","λa猫🐈"*16384,131072


def measure(cmd,data=b""):
    with tempfile.TemporaryFile() as f:
        f.write(data)
        f.seek(0)
        p=sp.run([timer,*cmd],stdin=f,capture_output=True,check=True)
    log,stats=p.stderr.decode().rsplit("\nMEASURE ",1)
    ns,rss=map(int,stats.split())
    return ns,rss,p.stdout.decode().strip(),log.strip()


def run(folder):
    writer=csv.writer(sys.stdout,delimiter="\t",lineterminator="\n")
    writer.writerow("program mode sample build build_kib frontend lower emit link bytes process run_kib kernel".split())
    modes=["stock","clif","llvm"]
    for name,dims,xs,expected in workloads():
        data=payload(xs)
        for i in range(6):
            for mode in modes[i%3:]+modes[:i%3]:
                dst=folder/f"{name}-{mode}-{i}"
                stock=mode=="stock"
                build=([TESS,"build","--backend","rust",SOURCES[name],"-o",dst] if stock else
                       [COMPILER,mode,SOURCES[name],dst,*([dims] if dims else [])])
                elapsed,rss,_,log=measure(build)
                phases=["-"]*4
                if not stock:
                    t={a:int(b) for a,b in (row.split() for row in log.splitlines())}
                    phases=[t["frontend_and_lower"]-t["lower"],t["lower"],t["emit"],t["link"]]
                runtime,mem,out,err=measure([dst,*stock_args(name,dims)] if stock else [dst],data)
                if result(0,out,err)!=expected:
                    raise ValueError((name,mode,out[:80]))
                kernel="-" if stock else float(measure([dst,"--bench"],data)[3])
                if i:
                    writer.writerow([name,mode,i,elapsed,rss,*phases,dst.stat().st_size,runtime,mem,kernel])
                    sys.stdout.flush()
                dst.unlink()


if __name__=="__main__":
    os.sched_setaffinity(0,{int(os.getenv("TRIAL_CPU","6"))})
    os.environ["TRIAL_TIMES"]="1"
    with tempfile.TemporaryDirectory(dir="target") as tmp:
        timer=Path(tmp)/"measure"
        sp.run(["gcc","-O2","performance/backends/measure.c","-o",timer],check=True)
        run(Path(tmp))

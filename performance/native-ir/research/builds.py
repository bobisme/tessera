"""Measure end-to-end compilation and request latency on a pinned core."""
from pathlib import Path
import os
import sys
import subprocess as sp
from time import perf_counter_ns
import tempfile
from contextlib import ExitStack
sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
from bench import workloads
from check import SOURCES, COMPILER, payload, result


def synthetic(tmp,kind,n):
    path=tmp/f"{kind}{n}.tes"
    helper="inc(x) : Int → Int ← x + 1\n" if kind=="helper" else ""
    op={"chain":"{a} + 1","helper":"inc({a})","branch":"if {a} > 0 then {a} + 1 else {a} - 1",
        "fan":"{a} + x"}[kind]
    lines=[helper+"main(x) : Int → Int ←","  y0 ← x + 1"]
    lines.extend(f"  y{i+1} ← "+op.format(a=f"y{i}") for i in range(n))
    path.write_text("\n".join([*lines,f"  y{n}"])+"\n")
    return path


def run(tmp,stack):
    timer=tmp/"timer"
    sp.run(["gcc","-O2","performance/backends/measure.c","-o",timer],check=True)
    servers={}
    print("case mode sample wall_ns rss_kib frontend_ns lower_ns emit_ns link_ns values blocks bytes",flush=True)
    def build(name,path,modes,dims,xs,expected,edit=False):
        for i in range(12):
            if edit:
                path.write_text(f"main(x) : Int → Int ← x + {i+1}\n")
                expected=i+2
            for mode in modes[i%len(modes):]+modes[:i%len(modes)]:
                dst=tmp/f"{name}-{mode}-{i}"
                args=["llvm" if mode=="llvm" else "clif",str(path),str(dst),*([dims] if dims else [])]
                env=dict(os.environ,TRIAL_TIMES="1")
                if "mold" in mode:
                    env["TRIAL_MOLD"]="1"
                if "batch" in mode:
                    start=perf_counter_ns()
                    if mode not in servers:
                        servers[mode]=stack.enter_context(sp.Popen([COMPILER,"--batch"],env=env,text=True,
                            stdin=sp.PIPE,stdout=sp.PIPE,stderr=sp.PIPE))
                    proc=servers[mode]
                    print("\t".join(args),file=proc.stdin,flush=True)
                    assert proc.stdout.readline().strip()=="ok"
                    ns=perf_counter_ns()-start
                    rss="-"
                    log="".join(proc.stderr.readline() for _ in range(6))
                else:
                    p=sp.run([timer,COMPILER,*args],capture_output=True,text=True,timeout=60,env=env)
                    log,stats=p.stderr.rsplit("\nMEASURE ",1)
                    ns,rss=stats.split()
                    if p.returncode:
                        if name.startswith("scale"):
                            print("unsupported",name,mode,log[:200],file=sys.stderr)
                            return
                        raise ValueError((args,log))
                t=dict(line.split() for line in log.splitlines())
                out=sp.check_output([dst],input=payload(xs)).decode().strip()
                assert result(0,out,"")==expected,(name,mode,out[:90])
                print(name,mode,i,ns,rss,int(t["frontend_and_lower"])-int(t["lower"]),t["lower"],
                      t["emit"],t["link"],t["ssa_values"],t["ssa_blocks"],dst.stat().st_size,flush=True)
    build("edit",tmp/"edit.tes",["clif","mold","batch","batch-mold"],"",[1],0,True)
    for p in servers.values():
        p.stdin.close()
        assert p.wait(timeout=10)==0
    for mode in servers:
        assert "13⟩" in sp.check_output([tmp/f"edit-{mode}-11"],input=b"1").decode()
    for name,dims,xs,expected in workloads():
        build(name,SOURCES[name],["clif","llvm"],dims,xs,expected)
    for kind in ("chain","fan","branch","helper"):
        for n in (16,128,1024):
            build(f"scale-{kind}-{n}",synthetic(tmp,kind,n),["clif","llvm"],"",[1],n+2)


if __name__=="__main__":
    os.sched_setaffinity(0,{int(os.getenv("TRIAL_CPU","6"))})
    with tempfile.TemporaryDirectory(dir="target") as d, ExitStack() as stack:
        run(Path(d),stack)

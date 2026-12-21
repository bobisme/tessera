import os
import sys
from pathlib import Path
import subprocess as sp
import tempfile

os.sched_setaffinity(0,{int(os.getenv("TRIAL_CPU","6"))})
root=Path(__file__).resolve().parent
cc=["gcc","-O3","-march=native","-Wall","-Werror"]
if "--direct" in sys.argv:
    cc.append("-DDIRECT_UPDATE")
with tempfile.TemporaryDirectory(dir="target") as d:
    folder=Path(d)
    timer=folder/"timer"
    sp.run([*cc,"performance/backends/measure.c","-o",timer],check=True)
    helper=folder/"helper.o"
    sp.run([*cc,"-x","c","-c",root/"helper.h","-o",helper],check=True)
    modes=[("inline",0),("element",1),("batch",256),("whole",0)]
    if "--cost" in sys.argv:
        print("case size round mode ns build_kib run_kib bytes")
        for i in range(12):
            for mode,n in modes[i%4:]+modes[:i%4]:
                args=["-DINLINE"] if mode=="inline" else ["-DSERVICE",helper]
                exe=folder/f"{mode}{i}"
                p=sp.run([timer,*cc,root/"calls.c",f"-DCHUNK={n}",*args,"-o",exe],capture_output=True,check=True)
                ns,rss=p.stderr.split()[-2:]
                q=sp.run([timer,exe,"2"],capture_output=True,check=True)
                print("build",65536,i,mode,int(ns),int(rss),int(q.stderr.split()[-1]),exe.stat().st_size)
        sys.exit()
    print("operation size round mode ns bytes")
    for mode,n in modes:
        args=["-DINLINE"] if mode=="inline" else ["-DSERVICE",helper]
        sp.run([*cc,root/"calls.c",f"-DCHUNK={n}",*args,"-o",folder/mode],check=True)
    for i in range(12):
        for mode,_ in modes[i%4:]+modes[:i%4]:
            exe=folder/mode
            t=sp.run([timer,exe],capture_output=True,check=True).stderr.split()[1]
            print("startup",0,i,mode,int(t),exe.stat().st_size)
            for k,case in enumerate(["utf8","map","alloc","early","late"]):
                print(case,65536,i,mode,float(sp.check_output([exe,str(k)])),exe.stat().st_size)

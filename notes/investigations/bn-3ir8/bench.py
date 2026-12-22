"""bn-3ir8 whole-process timing. protocol.md: CPU 6, one untimed warmup, 11 rotated paired samples.

usage: bench.py OUT.jsonl VARIANT=DIR[:BACKEND]...  (stock comes from the first DIR)
"""
import json, os, pathlib, random, statistics as st, subprocess as s, sys, time
CPU=6; OUT=pathlib.Path(sys.argv[1]); SEEDS=(19871,63371)
H=pathlib.Path("/tmp/opencode/ns/bench"); H.mkdir(exist_ok=True)
SIZES=[int(v) for v in os.environ.get("SIZES","1000,32000,1000000").split(",")]
SHAPES=os.environ.get("SHAPES","random,distinct,sorted,reversed,few").split(",")
P={"sort":"f(x) ← x → sort → sum\n","sum":"f(x) ← sum x\n",
   "rank":"f(x) ← x → frequencies → keysByCount(desc) → sum\n",
   "take10":"f(x) ← x → sort → take 10 → sum\n","top10":"f(x) ← x → sort → reverse → take 10 → sum\n","half":"f(x) ← x → sort → take 500000 → sum\n",
   "rank-asc":"f(x) ← x → frequencies → keysByCount(asc) → sum\n"}
P={k:v for k,v in P.items() if k in os.environ.get("PROGRAMS","sort,sum").split(",")}
def data(shape,n,seed):
    r=random.Random(seed*7919+n); lim=2**40
    if shape=="random": v=[r.randrange(-10**6,10**6) for _ in range(n)]      # duplicates at 1M
    elif shape=="few": v=[r.choice([-7*10**9,-3,0,5,11,10**6,4*10**9,2**39]) for _ in range(n)]
    elif shape=="few-dense": v=[r.randrange(0,100) for _ in range(n)]          # stock counts these
    else:
        v=set()
        while len(v)<n: v.update(r.randrange(-lim,lim) for _ in range(n-len(v)))
        v=list(v); r.shuffle(v)
        if shape!="distinct": v.sort(reverse=shape=="reversed")
        if shape=="nearly":
            v.sort()
            for _ in range(n//100): i,j=r.randrange(n),r.randrange(n); v[i],v[j]=v[j],v[i]
    q=H/f"{shape}-{n}-{seed}"
    if not q.exists(): q.write_text(" ".join(map(str,v)))
    return q
variants={}
for k,(a) in enumerate(sys.argv[2:]):
    name,d=a.split("=")
    for b in (["rust"] if k==0 else [])+["cranelift","llvm"]:
        for p,t in P.items():
            f=H/f"{p}.tes"; f.write_text(t); x=H/f"{p}-{name}-{b}"; x.unlink(missing_ok=True)
            c=[f"{d}/tessera","build",str(f),"--backend",b,"-o",str(x)]
            if b!="rust": c+=["--runtime-dir",f"{d}/pkg","--runtime-requirement",f"{d}/req.json"]
            q=s.run(c,capture_output=True,text=True); assert q.returncode==0,q.stderr
            variants.setdefault("stock" if b=="rust" else f"{name}-{b}",{})[p]=x
names=list(variants)
def run(x,i):
    """Wall ms, user+sys ms, peak RSS KiB, output."""
    out=os.open(H/"out",os.O_RDWR|os.O_CREAT|os.O_TRUNC)
    fd=os.open(i,os.O_RDONLY); t=time.perf_counter_ns()
    pid=os.posix_spawn(x,[str(x)] ,os.environ,file_actions=[(os.POSIX_SPAWN_DUP2,fd,0),(os.POSIX_SPAWN_DUP2,out,1)])
    _,status,ru=os.wait4(pid,0); t=time.perf_counter_ns()-t
    os.close(fd); os.lseek(out,0,0); o=os.read(out,10**6); os.close(out); assert status==0,(x,i)
    return t/1e6,(ru.ru_utime+ru.ru_stime)*1e3,ru.ru_maxrss,o
inputs={(sh,n,sd):data(sh,n,sd) for sh in SHAPES for n in SIZES for sd in SEEDS}
os.sched_setaffinity(0,{CPU})
with OUT.open("a") as out:
    out.write(json.dumps({"start":time.strftime("%F %T"),"load":os.getloadavg(),"cpu":CPU,"variants":names,"argv":sys.argv[1:]})+"\n")
    for (sh,n,sd),i in inputs.items():
        for p in P:
            reps=1 if n>=10**6 else 5   # a sample is the best-spaced mean of small runs
            runs={k:[] for k in names}; ref=None
            for r in range(12):
                for k in names[r%len(names):]+names[:r%len(names)]:
                    m=[run(variants[k][p],i) for _ in range(reps)]
                    ref=ref or m[0][3]; assert all(x[3]==ref for x in m),(k,p,sh,n)
                    if r: runs[k].append((sum(x[0] for x in m)/reps,sum(x[1] for x in m)/reps,max(x[2] for x in m)))
            row={"program":p,"shape":sh,"n":n,"seed":sd,"load":round(os.getloadavg()[0],1),"samples":runs}
            out.write(json.dumps(row)+"\n"); out.flush()
            base=[x[0] for x in runs["stock"]]
            line=f"{p:8} {sh:9} {n:8} {sd} stock {st.median(base):7.2f} {st.median(x[2] for x in runs['stock'])/1024:.0f}M"
            for k in names[1:]:
                v=[x[0] for x in runs[k]]; med=st.median(v); mad=st.median(abs(x-med) for x in v)
                slower=sum(a>b for a,b in zip(v,base))
                flag="?" if mad>.1*med or 2<slower<9 else ""
                line+=f" | {k} {st.median(x[2] for x in runs[k])/1024:.0f}M {med:7.2f} ({med/st.median(base):.2f}{flag})"
            print(line,flush=True)
    out.write(json.dumps({"end":time.strftime("%F %T"),"load":os.getloadavg()})+"\n")

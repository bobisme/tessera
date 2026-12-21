"""Summarize follow-up samples, excluding round zero from paired statistics."""
from collections import defaultdict
from pathlib import Path
from statistics import median
from math import ceil
import sys

root=Path(__file__).resolve().parent


def read(name):
    for line in (root/(name+".txt")).read_text().splitlines()[1:]:
        yield line.split()


def groups(name):
    data=defaultdict(lambda:defaultdict(dict))
    for row in read(name):
        if name=="builds":
            case,mode,i,value,*_=row
        else:
            a,b,i,mode,value,*_=row
            case=a+"-"+b
        assert int(i) not in data[case][mode]
        data[case][mode][int(i)]=float(value)
    for case,modes in data.items():
        assert all(set(v)==set(range(12)) for v in modes.values()),case
        yield case,{m:[v[i] for i in range(1,12)] for m,v in modes.items()}


def mad(values):
    mid=median(values)
    return median(abs(v-mid) for v in values)/mid


def quality(base,values):
    ratio=median(values)/median(base)
    if max(mad(base),mad(values))>.10:
        return "noisy"
    if abs(ratio-1)<.05:
        return "tie"
    if max(sum(a<b for a,b in zip(base,values)),sum(a>b for a,b in zip(base,values)))<9:
        return "split"
    return "faster" if ratio<1 else "slower"


for name in sys.argv[1:] or ["resident","mechanisms","builds","shapes","calls","alias"]:
    print(name,"case mode median_ns p95_ns MAD_pct ratio_to_first paired")
    for case,modes in groups(name):
        baseline={"resident":"stock","repeat":"stock","shapes":"dynamic","builds":"clif"}.get(name,next(iter(modes)))
        base=modes[baseline]
        for mode,v in modes.items():
            print(name,case,mode,f"{median(v):.3f}",f"{max(v):.3f}",f"{100*mad(v):.2f}",
                  f"{median(v)/median(base):.3f}" if name!="phases" else "-",
                  quality(base,v) if mode!=baseline and name!="phases" else "-")
    if name=="shapes":
        meta={(r[0]+"-"+r[1],r[3]):tuple(map(int,r[-2:])) for r in read(name)}
        print("reuse case extra_build_ns fixed_bytes min_calls_if_faster")
        for case,m in groups(name):
            ns,size=meta[case,"fixed"]
            delta=median(m["dynamic"])-median(m["fixed"])
            print("reuse",case,ns,size,ceil(ns/delta) if quality(m["dynamic"],m["fixed"])=="faster" else "-")

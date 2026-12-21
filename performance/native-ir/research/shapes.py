"""Specialize or bind the single length parameter in generated numeric LLVM."""
import os
from pathlib import Path
import subprocess as sp
import sys
import tempfile
from time import perf_counter_ns
from random import Random

HERE=Path(__file__).resolve().parent
sys.path.insert(0,str(HERE.parent))
from check import COMPILER,SOURCES,payload,result

MARK=987653
SIZES=[0,1,7,8,9,15,16,17,31,32,33,127,128,129,4093,65536]


def run(tmp):
    # Numeric kernels do not call runes. Pass the checked runtime length
    # in the third word, in place of the callback, only in this experiment.
    driver=(HERE.parent/"driver.c").read_text()
    driver=driver.replace("size_t rows=",'''char *end;
    if(argc<2) return 2;
    errno=0;
    size_t length=strtoul(argv[argc-1],&end,10);
    if(errno || end==argv[argc-1] || *end || length>16777216/ARGS ||
       (FIXED>=0 && length!=(size_t)FIXED)) return 2;
    argc--;
    size_t rows=''').replace("meta[0]","(length*ARGS)").replace("(uintptr_t)runes","length")
    (tmp/"driver.c").write_text(driver)
    print("program size round variant kernel_ns build_ns bytes")
    for name in ("sum","squares","dot","fused"):
        count=2 if name=="dot" else 1
        prefix=tmp/name
        sp.run([COMPILER,"both",SOURCES[name],prefix,f"n={MARK}"],check=True)
        template=prefix.with_suffix(".ll").read_text()
        assert template.count(str(MARK))==count and template.count("%v2)")==1
        assert "call i64 %" not in template and template.count("i64 %v2)")==1
        # Use the real failure-site table from the trial's SSA dump.
        import re
        sites=prefix.with_suffix(".ssa").read_text().split("sites: [")[1].split("]")[0]
        meta=[0,int(name=="dot"),0,0,1,1]
        for line,kind in re.findall(r'(\d+),\s*"(\w+)"',sites):
            meta.extend([int(line),{"sum":1,"elementwise":2}.get(kind,0)])
        assert len(meta)>6
        (tmp/"meta.c").write_text("const unsigned long meta[]={"+",".join(map(str,meta))+"};")
        def compile_one(size):
            out=tmp/f"{name}-{size}"
            ll=tmp/"build.ll"
            ll.write_text(template.replace(str(MARK),"%v2" if size<0 else str(size)))
            start=perf_counter_ns()
            sp.run(["clang","-Wno-override-module","-O3","-march=native",f"-DARGS={count}",
                    f"-DFIXED={size}",ll,tmp/"driver.c",tmp/"meta.c","-o",out],check=True)
            return out,perf_counter_ns()-start,out.stat().st_size
        dynamic=compile_one(-1)
        for n in SIZES:
            fixed=compile_one(n)
            rng=Random(19871)
            x=[rng.randint(-99,99) for _ in range(n)]
            expected={"sum":sum(x),"squares":sum(i*i for i in x),
                      "dot":sum(i*j for i,j in zip(x,reversed(x))),
                      "fused":sum((i+3)*(i-2) for i in x)}[name]
            data=payload(x+x[::-1] if count==2 else x)
            modes=[("dynamic",dynamic),("fixed",fixed)]
            for mode,(exe,_,_) in modes:
                for bad in [str(n+1),"-1","16777217","bad"]:
                    assert sp.run([exe,bad],input=data).returncode==2
            for i in range(12):
                for mode,(exe,ns,size) in modes[::(-1)**i]:
                    p=sp.run([exe,"--bench",str(n)],input=data,capture_output=True,check=True)
                    assert result(0,p.stdout.decode().strip(),"")==expected
                    print(name,n,i,mode,float(p.stderr),ns,size,flush=True)


if __name__=="__main__":
    os.sched_setaffinity(0,{int(os.getenv("TRIAL_CPU","6"))})
    with tempfile.TemporaryDirectory(dir="target") as d:
        run(Path(d))

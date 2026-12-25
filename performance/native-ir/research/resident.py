"""Instrument production Rust between input construction and formatting."""
import os
from pathlib import Path
from random import Random
import re
import subprocess as sp
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from bench import workloads
from check import COMPILER, SOURCES, TESS, payload, result, stock_args


def timed(body,output):
    return """
    {
        use std::hint::black_box as opaque;
        let start=std::time::Instant::now();
        let mut count=0u64;
        loop {
            """ + body + """
            let measured=opaque(""" + output + """);
            count+=1;
            if count%32==0 && start.elapsed().as_millis()>=30 {
                eprintln!("{:.3}", start.elapsed().as_nanos() as f64/count as f64);
                break measured
            }
        }
    }
    """


def instrument(src, name):
    if name == "filter":
        # Clone precisely the optimized dispatch and its fallback.
        a = src.index("pub fn kernel(xs:&[i64])")
        b = src.index("mod checked_runtime", a)
        inner = src[a:b].replace("Option<String>", "Option<i64>").replace(
            'Some(format!("⟨result: {v2}⟩"))', "Some(v2)")
        assert "format!" not in inner
        return src.replace("match kernel(&xs)", "let answer={"+inner+
                           timed("", "kernel(opaque(&xs)).unwrap()")+
                           '};'+timed('', 'format!("⟨result: {}⟩",opaque(&answer))')+
                           '; match Some(format!("⟨result: {answer}⟩"))')
    scalar = name in ("text","branch")
    if scalar:
        a = src.index("let v0 = arg0.clone();",src.index("pub fn run(raw:"))
        b = src.index('let output = format!("⟨result:',a)
        pre = "let arg0=opaque(&arg0);"
        if name=="branch":
            pre += "let arg1=opaque(&arg1);"
    else:
        inputs = 2 if name in ("dot","matmul") else 1
        a = src.index(f"let v{inputs}=",src.index("pub fn run(xs:"))
        b = src.index('Ok(format!("⟨result:',a)
        pre = "".join(f"let v{i}=opaque(&v{i});" for i in range(inputs))
    output = re.search(r"⟨result: \{(v\d+)\}",src[b:])[1]
    suffix="let warnings=Vec::new();" if scalar else ""
    formatting=timed("",'format!("⟨result: {}⟩",opaque(&'+output+'))')
    return src[:a]+f"let {output}="+timed(pre+src[a:b],output)+";"+formatting+";"+suffix+src[b:]


def data():
    yield from (("original",*w) for w in workloads())
    rng = Random(19871)
    x = [rng.randrange(-100,101) for _ in range(4093)]
    y = x[::-1]
    for name,expected in [("sum",sum(x)),("squares",sum(i*i for i in x)),
                          ("energy",sum(i*i for i in x)),("filter",sum(max(i,0) for i in x)),
                          ("fused",sum((i+3)*(i-2) for i in x)),("dot",sum(i*j for i,j in zip(x,y)))]:
        yield "held",name,"n=4093",x+y if name=="dot" else x,expected
    n=17
    yield "held","matmul","m=17,k=17,n=17",x[:n*n]+y[:n*n],[
        [sum(x[i*n+k]*y[k*n+j] for k in range(n)) for j in range(n)] for i in range(n)]
    yield "held","branch","",[5,47],42
    yield "held","text","","🐈λ",2


def run(tmp):
    rustc=sp.check_output(["rustup","which","rustc"],text=True).strip()
    print("set program round backend ns",flush=True)
    for tag,name,dims,xs,expected in data():
        rs=tmp/(name+".rs")
        stock=tmp/(name+"-resident")
        args=stock_args(name,dims)
        inp=payload(xs)
        if not stock.exists():
            env=dict(os.environ,PATH=f"{HERE}/capture:"+os.environ["PATH"],
                     REAL_RUSTC=rustc,CAPTURE_RS=str(rs))
            sp.run([TESS,"build","--backend","rust",SOURCES[name],"-o",tmp/name],check=True,env=env,stdout=sp.DEVNULL)
            rs.write_text(instrument(rs.read_text(),name))
            sp.run([rustc,"--edition","2024","-O","-C","target-cpu=native",rs,"-o",stock],check=True)
        original=sp.check_output([tmp/name,*args],input=inp).decode().strip()
        assert result(0,original,"")==expected
        prefix=tmp/(name+tag)
        sp.run([COMPILER,"both",SOURCES[name],prefix,*([dims] if dims else [])],check=True)
        modes=["stock","clif","llvm"]
        for i in range(12):
            for mode in modes[i%3:]+modes[:i%3]:
                cmd=[stock,*args] if mode=="stock" else [prefix.with_suffix("."+mode),"--bench"]
                p=sp.run(cmd,input=inp,capture_output=True,check=True)
                assert result(0,p.stdout.decode().strip(),"")==expected
                values=list(map(float,p.stderr.split()))
                assert len(values)==(2 if mode=="stock" else 1)
                print(tag,name,i,mode,values[0],flush=True)
                if mode=="stock":
                    print(tag,name,i,"format",values[1],file=sys.stderr,flush=True)
                    cells=len(expected)**2 if name=="matmul" else 1
                    p=sp.run([tmp/"allocation",str(cells)],capture_output=True,check=True)
                    print(tag,name,i,"allocation",float(p.stdout),file=sys.stderr,flush=True)


if __name__=="__main__":
    os.sched_setaffinity(0,{int(os.getenv("TRIAL_CPU","6"))})
    with tempfile.TemporaryDirectory(dir="target") as d:
        sp.run(["gcc","-O2",HERE/"allocation.c","-o",Path(d)/"allocation"],check=True)
        print("set program round phase ns",file=sys.stderr)
        run(Path(d))

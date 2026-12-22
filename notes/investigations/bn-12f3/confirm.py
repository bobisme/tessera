"""Confirm each differing input by editing the source; and compare with more seeds.
The input is run through a test that asserts the original's answer, taken from the
unedited source, so nothing here uses the mutation or search code."""
import subprocess,json,sys,os,re,shutil,concurrent.futures as cf
T="/home/bob/.cache/linear.gNvCbV/target-recq/release/tessera"
W="/home/bob/src/tessera/.maw/workspaces/survivor-inputs/"
SYM={"add":"+","subtract":"-","multiply":"×","divide":"÷","equal":"=","unequal":"≠","less":"<","less_or_equal":"≤","greater":">","greater_or_equal":"≥","and":"and","or":"or"}
D="/dev/shm/confirm"; shutil.rmtree(D,ignore_errors=True); os.makedirs(D)
SEEDS=range(1,21)
def run(args,cwd=None):
    try: return subprocess.run([T,"test",*args],capture_output=True,text=True,timeout=120,cwd=cwd)
    except subprocess.TimeoutExpired: return None
def literal(kind_free):  # shown text to source: a bare None needs its parentheses
    return re.sub(r'\bNone\b(?!\()','None()',kind_free)
def probe(lines,f,tag):
    """What the function gives for the input, printed by a test meant to fail."""
    args=literal(split_args(f["input"]))
    body=f'\ntest "probe"\n  found ← {f["function"]}({args})\n  assert f"{{shape(found)}}" = "?"\n' if False else f'\ntest "probe"\n  assert ({f["function"]}({args}), 0) = ({f["function"]}({args}), 1)\n'
    p=f"{D}/{tag}.tes"; open(p,"wb").write(b"\n".join(lines)+body.encode())
    r=run([p,"--json"])
    if r is None: return "hang"
    try: c=[c for c in json.loads(r.stdout)["cases"] if c["id"]["declaration"]["name"]=="probe"][0]
    except Exception: return "ERROR "+(r.stderr or r.stdout)[:300]
    x=c.get("failure") or {}
    return (x.get("message") or c.get("detail") or c["status"])[:600]
def split_args(s):
    # "a = 1, b = [..]" -> "1, [..]"; names come from the parameters
    out=[];depth=0;cur="";q=False;i=0
    while i<len(s):
        ch=s[i]
        if q:
            cur+=ch
            if ch=="\\": i+=1; cur+=s[i]
            elif ch=='"': q=False
        elif ch=='"': q=True; cur+=ch
        elif ch in "([⟨{": depth+=1; cur+=ch
        elif ch in ")]⟩}": depth-=1; cur+=ch
        elif ch=="," and depth==0: out.append(cur); cur=""
        else: cur+=ch
        i+=1
    out.append(cur)
    return ", ".join(x.strip().split(" = ",1)[1] for x in out)
paths=sys.argv[1:] or [f"/tmp/opencode/rt/mm_{m}.tes" for m in ["report","csv","stats"]]
seeds_hit=0; diffs=0; ok=0
for p in paths:
    d=json.loads(run(["--mutate",p,"--json"]).stdout); src=open(p,"rb").read().split(b"\n")
    base={k for k in SEEDS if run([p,"--seed",str(k)]).returncode!=0}
    if base: print(os.path.basename(p),"unedited file already fails with seeds",sorted(base))
    for n,m in enumerate(d["mutants"]):
        if m["status"]!="surviving": continue
        s=m["site"]; lines=list(src); l=lines[s["line"]-1]
        lines[s["line"]-1]=l[:s["start"]]+SYM[m["replacement"]].encode()+l[s["end"]:]
        b=os.path.basename(p)[:-4]; g=f"{D}/{b}_{n}.tes"; open(g,"wb").write(b"\n".join(lines))
        with cf.ThreadPoolExecutor(10) as ex:
            rs=list(ex.map(lambda k: run([g,"--seed",str(k)]),SEEDS))
        hit=[k for k,r in zip(SEEDS,rs) if k not in base and (r is None or r.returncode!=0)]; seeds_hit+=bool(hit)
        f=m["search"].get("difference"); verdict="-"
        if f:
            diffs+=1; a=probe(src,f,f"{b}_{n}_o"); c=probe(lines,f,f"{b}_{n}_m")
            good=a!=c and not a.startswith("ERROR") and not c.startswith("ERROR"); ok+=good
            verdict=("CONFIRMED" if good else "NOT CONFIRMED")
            if not good or "-v" in os.environ.get("V",""): verdict+=f"\n     o: {a}\n     m: {c}"
        print(f'{b}:{s["line"]}:{s["start"]} {m["original"]} | seeds that catch it: {len(hit)}/20 | search: {verdict}')
print("found",diffs,"confirmed",ok,"| caught by any of 20 seeds",seeds_hit)

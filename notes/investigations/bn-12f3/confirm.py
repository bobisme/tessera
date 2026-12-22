"""Check each found input without the mutation or search code: a test asserting the
original answer must pass on the source and fail, with a run-time result, once the
operator is edited in the text. Usage: confirm.py FILE..."""
import subprocess,json,sys,os,shutil,re
T=os.environ.get("TESSERA","tessera")
SYM={"add":"+","subtract":"-","multiply":"×","divide":"÷","equal":"=","unequal":"≠","less":"<","less_or_equal":"≤","greater":">","greater_or_equal":"≥","and":"and","or":"or"}
D="/tmp/opencode/confirm2"; shutil.rmtree(D,ignore_errors=True); os.makedirs(D)
def outcome(lines,test,tag):
    os.makedirs(f"{D}/{tag}"); p=f"{D}/{tag}/m.tes"
    open(p,"wb").write(b"\n".join(lines)+f'\n\ntest "probe"\n  {test}\n'.encode())
    r=subprocess.run([T,"test",p,"--json"],capture_output=True,text=True,timeout=120)
    if not r.stdout: return "ERROR "+r.stderr[:300]
    c=[c for c in json.loads(r.stdout)["cases"] if c["id"]["declaration"]["name"]=="probe"][0]
    if c["status"]=="passed": return "passed"
    f=c.get("failure")
    # A compile error has no failure record. It must not count as a difference.
    return "failed: "+f["message"][:160] if f else "ERROR "+str(c.get("detail"))[:300]
n=ok=0
for p in sys.argv[1:]:
    b=os.path.basename(p)[:-4]; src=open(p,"rb").read().split(b"\n")
    d=json.loads(subprocess.run([T,"test","--mutate",p,"--json"],capture_output=True,text=True).stdout)
    for i,m in enumerate(d["mutants"]):
        f=(m.get("search") or {}).get("difference")
        if not f: continue
        n+=1; s=m["site"]; lines=list(src); l=lines[s["line"]-1]
        lines[s["line"]-1]=l[:s["start"]]+SYM[m["replacement"]].encode()+l[s["end"]:]
        t=f.get("test")
        o,c=(outcome(src,t,f"{b}{i}o"),outcome(lines,t,f"{b}{i}c")) if t else ("no test","")
        good=o=="passed" and c.startswith("failed: "); ok+=good
        print(f'{"ok " if good else "BAD"} {b}:{s["line"]}:{s["start"]+1} {m["original"]} | {o} | {c}' + ("" if good else f" | {t}"))
print(f"{ok} of {n} confirmed")

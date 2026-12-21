import json,subprocess,time,statistics as st,sys
def pair(name,cmds,rounds=40):
    t=[[],[]]; out=[None,None]
    for r in range(rounds):
        for k in ((0,1) if r%2 else (1,0)):
            s=time.perf_counter(); p=subprocess.run(cmds[k],capture_output=True,text=True,stdin=subprocess.DEVNULL); t[k].append((time.perf_counter()-s)*1000); out[k]=p.stdout+p.stderr
    m=[st.median(x) for x in t]
    print(name,'median ms old %.2f new %.2f'%tuple(m),'new/old %.3f'%(m[1]/m[0]),'min ratio %.3f'%(min(t[1])/min(t[0])),'same' if out[0]==out[1] else 'DIFFERENT',out[1].strip()[:70].replace('\n',' '))
if __name__=='__main__':
    for n in (1000,4000):
        json.dump([list(range(n))],open(f'a{n}.json','w'))
        for f in ('appends','versions'):
            pair(f'{f} {n}',[['taskset','-c','11','./'+b,'run',f+'.tes',f'a{n}.json'] for b in ('tessera','new')])

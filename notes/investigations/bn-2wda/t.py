import json,subprocess,time,sys
for f in sys.argv[2:]:
    for n in map(int,sys.argv[1].split(',')):
        json.dump([list(range(n))],open('x.json','w')); out=[];row=[]
        for b in ('tessera','new'):
            best=9e9
            for _ in range(3):
                t=time.time(); r=subprocess.run(['./'+b,'run',f+'.tes','x.json'],capture_output=True,text=True); best=min(best,time.time()-t)
            out.append(r.stdout+r.stderr); row.append(round(best*1000,1))
        print(f,n,row,'same' if out[0]==out[1] else 'DIFFERENT',out[1].strip()[:110])

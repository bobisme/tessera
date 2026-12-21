from pair import pair
W='/home/bob/src/tessera/.maw/workspaces/dni-survey/examples/std-word-count-cli.tes'
import random
random.seed(1); w=[f"w{i}" for i in range(120)]
for n in (1000,100000):
    open(f'w{n}.txt','w').write(' '.join(random.choice(w) for _ in range(n)))
    pair(f'word-count {n} words',[['taskset','-c','11','./'+b,'run',W,'--fs-root=/tmp/opencode/growth','--stdout','--args',f'--read=w{n}.txt','--',f'w{n}.txt'] for b in ('tessera','new')])

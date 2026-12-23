import sys; sys.path.insert(0,'/home/bob/.cache/tessera-ready/b5/review/scratch')
from runport import run
print(run('dotenv-java-bbfbcfa6','mainX(xs: Seq String) → Seq (Result (Seq DotenvEntry) String) ← map(x ↦ parse([x], true), xs)',[["a=b # c\u2028d","a=b#c\rd"," a = 'x#y' # z","a=\"b\" # c","A.B-c=1#","=x"]]))

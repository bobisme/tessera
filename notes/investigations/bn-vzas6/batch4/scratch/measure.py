# usage: measure.py REPO REV PATH REGEX... : raw and code (no blank/comment) lines of the brace-matched body after each match
import sys,re,subprocess
repo,rev,path,*pats=sys.argv[1:]
src=subprocess.run(['git','-C',repo,'show',f'{rev}:{path}'],capture_output=True,text=True,check=True).stdout
def blank(s):
    # blank comments and strings, keep newlines; JS regex literals only when they contain quotes are rare
    out=[];i=0;n=len(s)
    while i<n:
        c=s[i]
        if s.startswith('//',i):
            while i<n and s[i]!='\n': out.append(' ');i+=1
        elif s.startswith('/*',i):
            j=s.find('*/',i)+2
            out.append(''.join(x if x=='\n' else ' ' for x in s[i:j]));i=j
        elif c in '"\'':
            out.append('s');i+=1
            while i<n and s[i]!=c and s[i]!='\n':
                i+=2 if s[i]=='\\' else 1
                out.append('s')
            i+=1
            out.append('s')
        else: out.append(c);i+=1
    return ''.join(out)
b=blank(src)
T=[0,0]
for p in pats:
    m=re.search(p,b)
    if not m: print('NOT FOUND',p);continue
    st=b.rfind('\n',0,m.start())+1
    i=b.index('{',m.end()-1); d=0
    while True:
        if b[i]=='{':d+=1
        elif b[i]=='}':
            d-=1
            if d==0:break
        i+=1
    body=b[st:i+1].split('\n'); code=[l for l in body if l.strip()]
    T[0]+=len(body);T[1]+=len(code)
    print(f'{p:60} raw {len(body):4} code {len(code):4}')
print('TOTAL raw',T[0],'code',T[1])

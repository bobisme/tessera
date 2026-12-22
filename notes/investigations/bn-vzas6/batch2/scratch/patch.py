p='/home/bob/.cache/tessera-ready/b2/review/scratch/build.py'
s=open(p).read()
def r(a,b):
    global s
    assert s.count(a)==1,(s.count(a),a); s=s.replace(a,b)
r("    ports[id]=dict(","    notes=notes.replace('Compared','Expected results worked out by hand from the source, then compared',1)\n    ports[id]=dict(")
r("and all agree with the original on my inputs (`scratch/own/`).","and all give the results I worked out by hand from the original source for my own inputs (`scratch/own/`). I could not run the originals, because upstream code is data only. In keras-9 my first expected values were wrong, not the port; I traced those three inputs again line by line.")
r(" The first kind is common enough that the skips alone overstate neither.","")
r("Three entries marked as not helpful had no message at all: a logic error in black-10, a wrong result in pandas-2, and the first of these is not a language problem.","Two entries marked as not helpful had no message at all: a logic error in black-10, which is not a language problem, and a wrong result in pandas-2, which I did not reproduce.")
r("I reproduced these and agree with the authors:","I reproduced these messages and agree with the authors that they do not help. Some come from my own experiments:")
open(p,'w').write(s)

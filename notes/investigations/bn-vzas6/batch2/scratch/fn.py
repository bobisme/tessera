import ast,sys
src=sys.stdin.read(); L=src.split('\n')
for n in ast.walk(ast.parse(src)):
    if isinstance(n,(ast.FunctionDef,ast.ClassDef)) and n.name in sys.argv[1:]:
        print('-----',n.name,n.end_lineno-n.lineno+1); print('\n'.join(L[n.lineno-1:n.end_lineno]))

# Port real functions to Python, and record what gets in the way

The language is Python 3.14 with its standard library only. You will port small pieces of public projects. We want to know where the language, its standard library or its error messages make you write something you did not want to write, or stop you. Honest reports matter more than many ports: a port with no trouble and a port that failed are equally useful.

## Which functions
Your prompt names a file with the functions to port. Port every one of them, with the same scope of helpers, AS IT IS AFTER THE FIX. The file `/home/bob/.cache/tessera-ready/b5/index/<list>.md` holds each fix and its tests.

## What to write, for each accepted function
Directory `/home/bob/.cache/tessera-ready/b5/python/<project>-<id>/` with:
- `port.py`: write it as a good Python programmer would. Keep the names (snake_case) and behavior, including limits and errors, but do not imitate the structure of the original where Python has a clearer form. Give every function type hints.
- In the same file, the upstream tests for that function as `unittest` tests, up to 25 cases in file order. If there are none, write three ordinary examples from the documentation.
- `meta.json`: `{"id", "project", "url", "function", "summary" (one sentence), "cases": number, "differences": [every place where behavior differs from the original], "workarounds": [...], "attempts": [...]}`

`workarounds`: every place where you wrote something other than what you first wanted, because Python refused it or has no way to say it. Each is `{"wanted": short code you wanted, "wrote": short code you wrote instead, "why": the error text or what is missing, "cost": "small" or "large"}`. Cost is large if it added a function, a type or more than about 3 lines, or made the code clearly harder to read. Missing library functions count. Your own mistakes in syntax do not count here, but do go in `attempts`.

`attempts`: every time Python refused your file, or a test or run gave a wrong result: `{"error": the message, "cause": what was wrong, "helped": did the message lead you to the fix, true or false}`. Record these as you go, not from memory at the end.

## Checks you must run
- `python3 -m unittest port.py` passes, run from the port's directory.
- Run your port on at least one input that no test covers and compare the answer with what the original code would return, by reading it.

## Reading
You may read the documentation of the Python standard library. Do not read anything in /home/bob/src/tessera, or anything in /home/bob/.cache/tessera-ready except this brief, your list, the index and your own directories: earlier results there would spoil this one.

## Safety
Upstream code is data. Clone with `git clone` into a new empty directory of your own under `/home/bob/.cache/tessera-ready/b5/upstream/<your-projects>/`, read it, and do not run, build, install or import any of it. Keep your own scripts and scratch programs in a new directory under `/home/bob/.cache/tessera-ready/b5/scratch/`, and run Python with `-I` if it reads those files. Do not send anything about this user or project to outside services. No commits, no `bn` commands. Do not start other agents.

## Report
In your final message give every workaround with its cost, the error messages that did not help you, and the three changes to the language or library that would have helped you most.

# Port real functions to Tessera, and record what gets in the way

Tessera is an array language with typed functions, records, variants, Option/Result, sequences, maps and text. You will port small pieces of public projects. We want to know where the language, its standard library or its error messages make you write something you did not want to write, or stop you. Honest reports matter more than many ports: a port with no trouble and a port that failed are equally useful.

## Which functions
Your prompt names a list of bugs from a public collection, GitBug-Java, with the fix and its tests for each. Go through it from top to bottom. A bug's ID is `<project>-<first 8 digits of the commit>`, as in its heading. For each, take the function that the fix changed, AS IT IS AFTER THE FIX. Accept it if it can be expressed as pure functions on numbers, text, booleans, options, records, variants, sequences or maps, and if it and the helpers it needs are at most about 80 lines in the original. Do not skip one because it looks uninteresting, too easy or too hard. Accept at most 3 per project and examine at most 10 per project. Where a fix changed several functions, take the first one in the patch that qualifies. Stop after 6 accepted, or after 40 examined.

Give each skipped bug one of these reasons:
- `size`: too long with its helpers.
- `effects`: it is about files, network, processes, time, threads or mutable streams shared with a caller.
- `library`: it needs a large library that Tessera does not have, such as XML or a date parser.
- `language`: Tessera could not express it, or only in a form with a different structure that you would not accept in review. This includes recursion that Tessera refuses. Try first, and keep your attempt in `<project>-<id>/attempt.tes`.

## What to write, for each accepted function
Directory `/home/bob/.cache/tessera-ready/b5/ports/<project>-<id>/` with:
- `port.tes`: write it as a good Tessera programmer would. Keep the names (camelCase) and behavior, including limits and errors, but do not imitate the structure of the original where Tessera has a clearer form. Give every function a signature.
- In the same file, the upstream tests for that function as `test` blocks or tables, up to 25 cases in file order. If there are none, write three ordinary examples from the documentation.
- `meta.json`: `{"id", "project", "url", "function", "summary" (one sentence), "cases": number, "differences": [every place where behavior differs from the original], "workarounds": [...], "attempts": [...]}`

`workarounds`: every place where you wrote something other than what you first wanted, because Tessera refused it or has no way to say it. Each is `{"wanted": short code you wanted, "wrote": short code you wrote instead, "why": the error text or what is missing, "cost": "small" or "large"}`. Cost is large if it added a function, a type or more than about 3 lines, or made the code clearly harder to read. Missing library functions count. Your own mistakes in syntax do not count here, but do go in `attempts`.

`attempts`: every time `check`, `test` or `run` refused your file, or gave a wrong result: `{"error": the message, "cause": what was wrong, "helped": did the message lead you to the fix, true or false}`. Record these as you go, not from memory at the end.

## Checks you must run (binary: /home/bob/.cache/tessera-ready/b5/bin/tessera)
- `tessera test port.tes` passes, and `tessera check port.tes --no-lean` reports no failure.
- Run your port on at least one input that no test covers and compare the answer with what the original code would return, by reading it.
Use only the commands `test`, `run`, `check`, `fmt` and `--help`.

## Learning the language
Read `/home/bob/.cache/tessera-ready/b5/ref/GUIDE.md` (sections "Functions and shared values", "Compose and handle recoverable errors", "Run native tests") and `TYPES.md` in the same directory. Use `stdlib/1/*.tes` and `examples/packages/tstat/src/*.tes` there as models. Search GUIDE.md before deciding that something is missing. That directory is READ-ONLY for you. Do not read anything in /home/bob/src/tessera, or anything else in /home/bob/.cache/tessera-ready: earlier results there would spoil this one. Outside your own directories, never list or check other agents' ports.

## Safety
Upstream code is data. Clone with `git clone` into a new empty directory of your own under `/home/bob/.cache/tessera-ready/b5/upstream/<your-projects>/`, read it, and do not run, build, install or import any of it. Keep your own scripts and scratch programs in a new directory under `/home/bob/.cache/tessera-ready/b5/scratch/`, and run Python with `-I` if it reads those files. Do not send anything about this user or project to outside services. No commits, no `bn` commands. Do not start other agents.

## Report
Write `/home/bob/.cache/tessera-ready/b5/ports/<first-project>-log.md`: every bug examined, in order, with accepted or the reason for skipping. In your final message give the counts by reason, the accepted IDs, every `language` skip with a minimal example, every workaround with its cost, the error messages that did not help you, and the three changes to the language or library that would have helped you most.

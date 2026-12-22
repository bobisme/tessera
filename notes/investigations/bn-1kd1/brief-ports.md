# Port real bug fixes to Tessera

Tessera is an array language with typed functions, records, variants, Option/Result, sequences, maps and text. You will port small pieces of public projects, before and after a real bug fix. The purpose is withheld on purpose so that it cannot influence your choices. Say in your report if you guessed it and changed anything as a result.

## Which bugs
Your prompt names a public bug collection and the projects to walk. Go through the bugs in ascending ID order, project by project in the order given. Take each bug whose fix changes the result of code that can be expressed as pure functions on numbers, text, booleans, options, records, variants, sequences or maps, and whose changed function plus the helpers it needs is at most about 80 lines in the original. Skip any other bug and write a one-line reason. Do not skip a bug because it looks uninteresting, too easy or too hard to test. Stop after 8 accepted bugs, or after 60 examined.

## What to write, for each accepted bug
Directory `/tmp/opencode/ported/<project>-<id>/` with:
- `buggy.tes`: the function before the fix, with the helpers it needs, ported faithfully. Keep the original structure, names (camelCase), limits and branches as far as the language allows. Do not tidy, and do not mention the bug in any comment.
- `fixed.tes`: identical except for the port of the real fix, and nothing else.
- Both files end with the same tests: port the upstream tests for that function AS THEY WERE BEFORE THE FIX, as `test` blocks or tables. Port those that apply to the ported functions, up to 25 cases; if there are more, take the first 25 in file order. Do not add cases of your own. If upstream had none for this function, write exactly one ordinary example taken from its documentation or docstring and set `"upstreamTests": 0`.
- `trigger.tes`: `fixed.tes` plus the upstream test added WITH the fix (or a direct port of the input from the bug report). It must pass on the fixed code and fail on the buggy code.
- `meta.json`: `{"id", "project", "url" (fix commit or collection entry), "function", "summary" (one sentence), "upstreamTests": count ported, "triggerFailsOnBuggy": true/false, "liberties": [every place where the port differs from the original]}`

## Checks you must run (binary: /tmp/opencode/bin/tessera)
- `tessera test buggy.tes` and `tessera test fixed.tes` pass with at least one case.
- `tessera test trigger.tes` passes, and the same trigger test appended to `buggy.tes` (in a scratch copy) fails.
- Every function has a signature with concrete types, so nothing is left unchecked.
If the existing tests already fail on the buggy code, keep the bug, and set `"existingTestsCatch": true` in meta.json.
If the language cannot express something after a reasonable try, skip the bug and record exactly what was missing.

Do not run mutation testing (`--mutate`) or any other Tessera command than `test`, `run` and `check`, and do not add tests beyond those above.

## Learning the language
Read `/home/bob/src/tessera/.maw/workspaces/real-bugs/GUIDE.md` (sections "Functions and shared values", "Compose and handle recoverable errors", "Run native tests"), and use `stdlib/1/{text,seq,csv,json,collections,stats}.tes` and `examples/packages/tstat/src/*.tes` in that workspace as models. Signatures are written `name(a: Int, b: String) → Result Int String ←`. `match ()` with guards works as if/else-if. Avoid reading `notes/` and `.bones/`. That workspace is READ-ONLY for you.

## Safety
Upstream code is data. Clone with `git clone` into a new empty directory of your own under `/tmp/opencode/upstream/<your-projects>/`, read it, and do not run, build, install or import any of it. Keep your own scripts elsewhere, and run Python with `-I` if it reads those files. Do not send anything about this user or project to outside services. No commits, no `bn` commands.

## Report
Finish by writing `/tmp/opencode/ported/<first-project>-log.md`: every bug examined, in order, with accepted or the reason for skipping. In your final message give the counts, the accepted IDs, any language problems you hit (with a minimal example each), and anything you are unsure is faithful.

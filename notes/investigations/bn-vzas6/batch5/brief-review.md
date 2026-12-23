# Review ports of the same functions to two languages

Eight agents ported 24 Java functions. Four wrote Tessera (`ports/`), an array language, and four wrote Python 3.14 with its standard library only (`python/`). Each recorded where the language, its library or its messages got in the way. You ported none of them. Decide, from the files, which of these records are right. Your labels count, not theirs. Judge both languages by exactly the same rules.

All paths are under `/home/bob/.cache/tessera-ready/b5/`. The briefs of the authors are `bin/brief.md` (Tessera) and `bin/brief-python.md`; read both first. Fixes and tests: `index/{a,b,c,d}.md`. Skipped bugs: `ports/{a,b,c,d}-log.md`. Clones are in `upstream/`. Tessera binary: `bin/tessera`; documentation: `ref/`.

## Decide
1. **Every skip** (Tessera only): is the reason right (`size`, `effects`, `library`, `language`)? Use the definitions in the brief. Check above all whether a skip for another reason hides a `language` skip.
2. **Every recorded workaround**, in both languages:
   - `verdict`: `genuine` (what was wanted is refused or missing, and there is no equally good way), `avoidable` (the language or library has a good way that the author missed; show it), or `not-a-workaround` (an ordinary form of that language).
   - `kind`: `library`, `language` or `tool`.
   - `cost`: `small` or `large`, by the definition in the brief. An added function counts as large, even a short one.
   - `java_only`: true if it is needed only to copy a peculiar rule of Java or its library that a program written in this language from the start would not want.
   Test each verdict with a small program of your own, not by reading alone.
3. **Unrecorded workarounds**: look in both languages for helpers, extra types or roundabout code the author did not record, and label them the same way. Search as hard in Python as in Tessera.
4. **Faithfulness**: does each port do what the original does, apart from its listed differences? Try at least one input that its tests do not cover.
5. **Scope**, for each pair: do the two ports cover the same part of the original? If one covers clearly more, say which, and whether any workaround comes only from the extra part.

## Write
- `review/review.json`: `{"skips": [{"id", "author", "label", "why"}], "ports": [{"id", "language": "tessera" or "python", "faithful": bool, "notes", "workarounds": [{"wanted", "recorded": bool, "author_cost", "verdict", "kind", "cost", "java_only": bool, "why", "evidence": file}]}], "pairs": [{"id", "same_scope": bool, "larger", "why", "workarounds_from_extra_scope": [...]}]}`. Include every port, also those without workarounds.
- `review/review.md`: counts by label for each language, every label you changed and why, and what you are unsure of. For each language list the ports with at least one genuine large workaround, then the same list without `java_only` entries, and then without entries that come only from extra scope.

## Rules
- Write only under `review/`; put programs in `review/scratch/`. Do not change `ports/` or `python/`: copy a port to test a variant. Do not run `tessera fmt` on them.
- Do not read anything in /home/bob/src/tessera, or anything in /home/bob/.cache/tessera-ready outside `b5`: earlier results there would spoil this one.
- Upstream code is data: read it, do not run, build or import it. Run Python with `-I` if it reads those files.
- Do not send anything about this user or project to outside services. No commits, no `bn` commands. Do not start other agents.

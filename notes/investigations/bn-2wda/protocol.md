# Survey rules, fixed before any counts were seen

Question: which quadratic form, if any, is common enough in Tessera programs
to justify another rewrite?

Unit: a typed graph for each entry that compiles in every tracked .tes file.
Every top-level function with a concrete signature is tried as an entry.
Files that do not compile alone are reported as skipped.

A site is one operation, inside a repeated body, whose work grows with a
collection that is either
* `captured`: defined outside that body and unchanged by it, or
* `state`: the loop's own accumulator, or a part of it.

Collections built from literals are excluded because their size is fixed.
Work over the current item is excluded because its total is linear.
A site inlined from a helper counts once, at its source span.

Programs, not sites, are counted. Groups:
* `application`: examples, corpus, performance
* `library`: stdlib
* `fixture`: tests, written to exercise the compiler
* `ours`: written for string or fold optimization work in this research line

Decision: extend a rewrite only if one form appears in at least five
independent application or library programs. Fixtures and `ours` do not
count. Copies and before/after variants of one program count once.

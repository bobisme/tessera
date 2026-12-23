# Can Tessera tell that a recursive function finishes?

Bone `bn-v1klh`, step one. **Yes, for the cases that asked for it.** The mark, fixed on the bone before the check was built, was that JxPath-4, JxPath-8, JxPath-10 and luigi-6 are all accepted. They are.

| Case | Result | Time for the check |
|---|---|---|
| JxPath-4, text of a tree | accepted | 0.6 ms |
| JxPath-8, compare nested values | accepted | 0.6 ms |
| JxPath-10, the same, reduced | accepted | 0.2 ms |
| luigi-6, freeze nested values | accepted | 0.1 ms |
| Gson-1, rebuild a type | accepted, two groups | 0.4 ms |
| Gson-16, resolve type variables | refused | 0.1 ms |
| Gson-18 | refused, because it calls Gson-16 | |

Times are from one run on a busy machine.

## How it works

`src/modules/descent.rs` records, for each call inside a recursive group, which arguments are parts of which parameters. It follows matches, lambdas, sequence and map functions, and the bodies of library functions such as `seq.any`. Then it applies the size-change test: no chain of calls may repeat without some argument shrinking each time. In JxPath-8 the operands change places, so a rule about one fixed argument would refuse it.

## What it refuses

- Counting down an `Int`. `iterate` and `loopFuel` remain for that.
- Following references through a table, as in Gson-16. It does finish, because the set of visited names grows, but no argument shrinks.
- `slice(1, length(xs), xs)`, which may be the whole list. The pattern `[_, ..rest]` works.
- A recursive function that is stored, returned or passed to an unknown function.

## Limits

- The module is compiled only for tests. Recursion is still refused everywhere.
- The first four sources were written by the porting agents and the reviewer. The two Gson files are reduced ports, written for this check by its author and not run.
- Functions from other user modules count as unknown for now. Only the standard library is followed.
- The argument that accepted functions finish is informal, and nobody else has reviewed it. Tests cover 9 accepted and 11 refused shapes besides these cases.
- Finishing is not the same as fitting on the stack. Deep values need a depth limit with a clear error.

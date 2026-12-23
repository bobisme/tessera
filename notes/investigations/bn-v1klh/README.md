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

## Step two: real calls

Each recursive function is compiled once, as an entry of its own, and called with checked arguments (`src/composite/scalars/recursion.rs`). JxPath-4, JxPath-10 and luigi-6 now pass their tests as the porting agents wrote them. JxPath-8 is accepted by the check but still refused, because it passes a function through its own calls (bn-zxb3j).

Chains 9,999 calls deep run. The 10,001st call fails with a resource limit.

## Independent review

A reviewer who did not write the check attacked the first version (`cb95aeaa`) and found nine programs that it accepted but that can call themselves forever. Recursion was still refused everywhere at that point. There were five faults:

1. `[_, ..]` without a name swallowed the closing bracket, so later parts were read as items of the list.
2. A range such as `0..9` in a pattern shifted the parts after it.
3. The early return of `?` was ignored, so an `Err` could carry the whole value back.
4. Calls in `requires` and `ensures` were not examined.
5. In a function without named parameters, a bare function name can be a call with the unnamed input.

The pattern reader now refuses anything it cannot account for exactly. Early returns are joined to the result. Calls back from a contract, and recursive functions without named parameters, are refused. All nine programs are tests. The reviewer also compared the size-change step with a full closure on 20,000 random call sets and found no disagreement; that is a test too.

A second round, on the fixed check with real calls, found one more: a function captured by a lambda and used only inside an f-string was missed. It also crashed the process in two ways, with `parMap` workers that started deep and with very large function bodies. All three are fixed and tested. Each thread now measures the stack it has used. Values matched separate Python versions in 3,720 random cases, and no effect got in. The fixes from this second round have been tested but not reviewed again.

If a fault remains, a function that never finishes stops at the depth limit.

## Limits

- Recursion over a list keeps every copied tail: 9,999 items took 2.5 GB in the review.
- Step one compiled the module only for tests. Step two uses it to admit recursive functions.
- The first four sources were written by the porting agents and the reviewer. The two Gson files are reduced ports, written for this check by its author and not run.
- Functions from other user modules count as unknown for now. Only the standard library is followed.
- The argument that accepted functions finish is informal. The review below tests it, and does not prove it.
- Finishing is not the same as fitting on the stack. Deep values need a depth limit with a clear error.

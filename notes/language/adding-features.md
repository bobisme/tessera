# Adding features

Rules for deciding what to add to the language, the standard library and the
compiler (`bn-3b6i`). They come from the
[consolidation note](../misc/2026-12-21-consolidation-direction.md).

## Build ahead only where the design is settled

Do not wait for a program to ask for something we can already anticipate.
Before adding a feature, ask two questions (`bn-3la55`):

- **Do we already know the right design?**
- **What does a wrong guess cost?**

| | When | Examples |
|---|---|---|
| **Build ahead** | Comparable languages have settled the design, or it is small and easy to undo | Everyday library functions, computing constants once, trying every case of a small property |
| **Wait for real uses** | The design is new, or it is large and hard to undo | Shape-generic types, array modifiers, most of the hold list in `bn-2rkg` |

If you are unsure which row applies, wait.

**To build ahead**, say on the bone where the design comes from, who will use
it, and show the code it makes possible. A feature nobody is expected to use
stays out, however settled its design. Work already under way still comes first.

**To add something that waits**, show on its bone:

1. **A real program that needs it.** `tstat` (`bn-2h1n`) is the main source.
   A test written for the feature does not count.
2. **A second use** elsewhere in the repository.
3. **The code we want to write and the code we have to write today.**

Large ideas waiting for a use are listed in `bn-2rkg`. Add evidence there.

Library code written in Tessera is the cheapest to add, because it usually needs
no compiler work. New syntax is the most expensive: it has to work in `check`,
`run`, the editor and native builds.

Either way, build the general form. Third-party packages must be able to use it
the same way the standard library does. Do not add Rust, an intrinsic or a
compiler rewrite that serves one application.

## Fewer tokens are not a goal

Agents know some languages from their training, and those will always take fewer tokens to write (Bob, 2026-12-26). Do not
propose or reject a feature because of tokens, and do not start studies to bring them down. Ask instead whether agents get it
right, and whether it helps with what other languages do not offer: programs that can only do what they are allowed to, that
stop instead of giving a wrong result, and that are small and fast. Four studies tried to make authors cheaper through
better checks or guidance, and none did (`bn-37ntn`).

## An intrinsic needs a reason

Write library code in Tessera unless the operation:

- is an essential language primitive;
- needs the host: files, network, clocks, scheduling, cryptography, storage; or
- speeds up a definition that also exists in Tessera and is tested against it.

If the real reason is a missing language feature, treat it as a workaround.

## Every workaround gets a bone

File what was missing, and name the bone in a comment where the workaround is:

```text
# Workaround for bn-3c1t: mean does not accept Seq yet.
```

Search for an existing bone first and add your case to it. When the bone is
fixed, remove its workarounds. Finishing an application by quietly avoiding
gaps defeats the purpose of writing it.

## Special-case optimizations are paused

Start a new one only when a profile of a real program shows the cost, and
put that profile on the bone. Benchmarks written to show off the
optimization do not count.

- Work already in progress may finish.
- Correctness fixes, regressions, and native support for operations that
  real programs use are not affected.
- Prefer extending a general transformation to adding another special case.

`bn-2wda` surveys where real programs do quadratic work, and can supply
the evidence.

## New operations work everywhere, or say where they do not

`check`, `run` and the editor must agree on every program. A backend that
does not support an operation refuses it with a message naming the
operation and its source line. It never fails inside generated code.

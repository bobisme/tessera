use crate::{
    modules::Project,
    native_ssa::{FunctionId, Op},
};

/// The copies in recursive functions.
fn copies(source: &str) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    std::fs::write(&path, source).unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    linked
        .with_native_ssa_launcher(|module, _, _| {
            assert!(!module.recursive.is_empty());
            let members = module.recursive.iter().flatten();
            let name = |id: FunctionId| module.functions[id.0].name.clone();
            let bodies = members.map(|id| module.functions[id.0].body.as_ref().unwrap());
            let blocks = bodies.flat_map(|body| &body.blocks);
            let instructions = blocks.flat_map(|block| &block.instructions);
            let called = instructions.filter_map(|instruction| match instruction.op {
                Op::Call(callee, _) => Some(name(callee)),
                _ => None,
            });
            called.filter(|name| name.contains("_copy_")).collect()
        })
        .unwrap()
}

/// Results are right either way, so only the code shows a needless copy.
#[test]
fn arguments_are_lent_or_handed_over_without_a_copy() {
    let tree = "type Tree ← Leaf(Int) | Node(Seq Tree)\n";
    for source in [
            // Every item is a view of the list that it is in.
            format!("{tree}total(t: Tree) → Int ← match t\n  Leaf(n) → n\n  Node(ts) → sum(map(total, ts))\nmain(n: Int) → Int ← total(Node([Leaf(n)]))\n"),
            // The rest is new at every call. The table is only passed on.
            "pick(ks: Seq Int, table: Seq String) → Int ← match ks\n  [] → 0\n  [k, ..rest] → length(toRunes(table[k])) + pick(rest, table)\nmain(ks: Seq Int, table: Seq String) → Int ← pick(ks, table)\n".to_owned(),
            // One call gets something new, but the other still needs the list.
            "f(ks: Seq Int, all: Seq Int) → Int ← match ks\n  [] → length(all)\n  [k, ..rest] → f(rest, all) + f(rest, [..all, k])\nmain(ks: Seq Int) → Int ← f(ks, [])\n".to_owned(),
            // What one lends decides what the others can take over: `g` keeps the
            // table for its second call, so `f` cannot get it for good either.
            "f(ks: Seq Int, table: Seq Int) → Int ← match ks\n  [] → length(table)\n  [k, ..rest] → k + g(table, rest)\ng(table: Seq Int, ks: Seq Int) → Int ← match ks\n  [] → 0\n  [_, ..rest] → f(rest, table) + f(rest, [..table, 1])\nmain(ks: Seq Int, table: Seq Int) → Int ← f(ks, table)\n".to_owned(),
    ] {
        assert_eq!(copies(&source), Vec::<String>::new(), "{source}");
    }
}

/// Without a signature, no call of these is compiled once: each is 255 calls.
const LARGE: &str = "p0(x) ← if x > 0 then x else 1\np1(x) ← p0(p0(x))\np2(x) ← p1(p1(x))\np3(x) ← p2(p2(x))\np4(x) ← p3(p3(x))\np5(x) ← p4(p4(x))\np6(x) ← p5(p5(x))\np7(x) ← p6(p6(x))\n";

/// `call` with 40 different arguments.
fn many(call: impl Fn(usize) -> String) -> String {
    let calls: Vec<_> = (0..40).map(call).collect();
    format!("sum([{}])", calls.join(", "))
}

/// The functions with a body, or why there is no module.
fn functions(source: &str) -> Result<Vec<String>, String> {
    Ok(called(source)?.0)
}

/// Also how many sites are named.
fn called(source: &str) -> Result<(Vec<String>, usize), String> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    std::fs::write(&path, source).unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    linked
        .with_native_ssa_launcher(|module, _, _| {
            let functions = module.functions.iter().filter(|f| f.body.is_some());
            let names = functions.map(|f| f.name.clone());
            let names = names.filter(|name| !name.contains("body")).collect();
            (names, module.named_sites)
        })
        .map_err(|failure| failure.message.clone())
}

#[test]
fn a_function_that_is_compiled_once_is_a_function_of_the_module() {
    let calls = many(|i| format!("h(x + {i})"));
    let source = |main: &str| format!("{LARGE}h(x: Int) → Int ← quotient(12, x) + p7(x)\n{main}");
    let program = source(&format!("main(x: Int) → Int ← {calls}\n"));
    assert_eq!(functions(&program).unwrap(), ["main", "h"]);
    // Few calls are expanded, as in the interpreter.
    let small = source("main(x: Int) → Int ← h(x) + h(x + 1)\n");
    assert_eq!(functions(&small).unwrap(), ["main"]);
    // Each function calls the one before it twice. Its calls copy only the
    // sites that name no call yet, or there would be millions.
    let mut chain = "s0(x: Int) → Int ← quotient(x × 3, 7)\n".to_owned();
    for i in 1..=24 {
        let last = i - 1;
        chain += &format!("s{i}(x: Int) → Int ← s{last}(s{last}(x) + {i})\n");
    }
    let found = functions(&format!("{chain}main(x: Int) → Int ← s24(x)\n")).unwrap();
    assert!(found.len() > 2, "{found:?}");
    // The plan of a recursive function has its own.
    let inside = source(&format!(
        "f(xs: Seq Int) → Int ← match xs\n  [] → 0\n  [x, ..rest] → {calls} + f(rest)\nmain(xs: Seq Int) → Int ← f(xs)\n"
    ));
    assert_eq!(functions(&inside).unwrap(), ["main", "h", "f"]);
}

/// It only reads the list, so the caller keeps it and copies nothing.
#[test]
fn a_function_that_is_compiled_once_borrows_what_it_reads() {
    let source = format!(
        "{LARGE}h(x: Int, xs: Seq Int) → Int ← xs[x] + p7(x)\nmain(x: Int, n: Int) → (Int, Seq Int) ←\n  xs ← [x, n]\n  ({} + length(xs), xs)\n",
        many(|i| format!("h(x + {i}, xs)"))
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    std::fs::write(&path, source).unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    let copies = linked.with_native_ssa_launcher(|module, _, _| {
        let bodies = module.functions.iter().filter_map(|f| f.body.as_ref());
        let blocks = bodies.flat_map(|body| &body.blocks);
        let called = blocks.flat_map(|block| &block.instructions);
        let copies = called.filter(|instruction| match instruction.op {
            Op::Call(callee, _) => module.functions[callee.0].name.contains("_copy_"),
            _ => false,
        });
        copies.count()
    });
    assert_eq!(copies.unwrap(), 0);
}

/// The depth would start again at 0.
#[test]
fn a_recursive_function_cannot_reach_another_through_one_that_is_compiled_once() {
    let calls = many(|i| format!("h(x + {i}, xs)"));
    let source = format!(
        "{LARGE}deep(xs: Seq Int) → Int ← match xs\n  [] → 0\n  [y, ..rest] → y + deep(rest)\nh(x: Int, xs: Seq Int) → Int ← deep(xs) + p7(x)\nf(xs: Seq Int) → Int ← match xs\n  [] → 0\n  [x, ..rest] → {calls} + f(rest)\n"
    );
    let program = format!("{source}main(xs: Seq Int) → Int ← f(xs)\n");
    let why = functions(&program).unwrap_err();
    assert!(
        why.contains("cannot call 'h' from a recursive function yet"),
        "{why}"
    );
    let program = format!("{source}main(xs: Seq Int, x: Int) → Int ← {calls}\n");
    assert_eq!(functions(&program).unwrap(), ["main", "deep", "h"]);
}

/// Which call a failure names is decided by the innermost one, and by the
/// outermost one of a recursive function. So only the first has named sites.
#[test]
fn only_what_no_recursive_function_calls_has_named_sites() {
    let calls = many(|i| format!("h(x + {i})"));
    // The division in `q` names its call in `h`. The one in `h` names none.
    let source =
        format!("{LARGE}q(x) ← quotient(12, x)\nh(x: Int) → Int ← quotient(5, x) + q(x) + p7(x)\n");
    let program = format!("{source}main(x: Int) → Int ← {calls}\n");
    assert!(called(&program).unwrap().1 > 0);
    let inside = format!(
        "{source}f(xs: Seq Int) → Int ← match xs\n  [] → 0\n  [x, ..rest] → {calls} + f(rest)\n"
    );
    let program = format!("{inside}main(xs: Seq Int) → Int ← f(xs)\n");
    assert_eq!(called(&program).unwrap().1, 0);
    // Each has its own body of `h`.
    let program = format!("{inside}main(xs: Seq Int, x: Int) → Int ← f(xs) + {calls}\n");
    let (names, named) = called(&program).unwrap();
    assert!(named > 0);
    assert_eq!(
        names.iter().filter(|name| name.starts_with('h')).count(),
        2,
        "{names:?}"
    );
}

/// How many functions stand for equal expanded bodies.
fn shared_bodies(source: &str) -> usize {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    std::fs::write(&path, source).unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    let count = linked.with_native_ssa_launcher(|module, _, _| {
        let names = module.functions.iter().map(|f| f.name.as_str());
        names.filter(|name| name.starts_with("shared body")).count()
    });
    count.unwrap()
}

/// LLVM needs twice the time for a program where such bodies stay expanded.
#[test]
fn equal_bodies_are_shared_around_a_call() {
    let lines: String = (1..40)
        .map(|i| format!("  w{i} ← quotient(w{} × 7, {i}) + k\n", i - 1))
        .collect();
    let body = format!("two(x, k) ←\n  w0 ← x\n{lines}  h(w39, k) + w39\n");
    let once = format!("{LARGE}h(x: Int, k: Int) → Int ← quotient(12, x) + p7(k)\n");
    let calls = many(|i| format!("h(x + {i}, 1)"));
    let recursive = "f(ts: Seq Int) → Int ← match ts\n  [] → 0\n  [y, ..rest] → y + f(rest)\nh(x, k) ← f([x, k])\n";
    // A loop that calls it once in each turn has a body that runs long enough.
    let looped = "sum(map(y ↦ two(y, 3), [x, 2]))";
    for (name, source) in [
        (
            "once",
            format!(
                "{once}{body}main(x: Int) → Int ← two(x, 1) + two(x, 2) + {looped} + {calls}\n"
            ),
        ),
        (
            "recursive",
            format!("{recursive}{body}main(x: Int) → Int ← two(x, 1) + two(x, 2) + {looped}\n"),
        ),
        (
            "only in loops",
            format!(
                "{once}{body}main(x: Int) → Int ← {looped} + {} + {calls}\n",
                looped.replace('3', "4")
            ),
        ),
    ] {
        assert_eq!(shared_bodies(&source), 1, "{name}");
    }
}

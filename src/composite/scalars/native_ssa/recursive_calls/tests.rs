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

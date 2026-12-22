use super::text::tests::run_fixture;
use crate::{
    FailureClass,
    modules::{Linked, Project},
    native_ssa::{
        self, FunctionId, Op, Terminator, Verified,
        storage::{StorageProblem, StorageVerified},
    },
};
use std::{fmt::Write, fs, path::Path};

#[test]
fn frequency_owner_is_released_after_lookup_and_on_each_checked_exit() {
    let dir = tempfile::tempdir().unwrap();
    let linked = linked(
        dir.path(),
        "main(xs, key) : Seq Int × Int → Int ← mapGet(key, frequencies(xs))\n",
    );
    linked
        .with_native_tables(|checked, entry| {
            let module = checked.ssa();
            let site = |class, operation| {
                module
                    .failure_sites
                    .iter()
                    .position(|site| site.class == class && site.operation == operation)
                    .unwrap()
            };
            let absent = site(FailureClass::Precondition, "mapGet");
            let allocation = site(FailureClass::HostAbort, "frequencies");
            // Six header words, two rows of two words, and four index slots.
            let block = 8 * (6 + 4 + 4);
            let code = format!(
                r#"
use sequence_i64_v1::accounting;
fn main() {{
    let input = [i64::MAX, i64::MIN, i64::MAX];
    let mut args = [input.as_ptr() as u64, input.len() as u64, 0];
    let mut out = [71,72,73];
    let mut failure = [91,92,93,94];

    assert_eq!(invoke(&args, &mut out, &mut failure), 1);
    assert_eq!(out, [71,72,73]);
    assert_eq!(failure, [{absent},0,0,94]);
    assert_eq!(accounting::counts(), (1,1,0));
    assert_eq!(accounting::release_calls(), 1);
    assert_eq!(accounting::peak_bytes(), {block});

    args[2] = i64::MAX as u64;
    accounting::deny_next();
    assert_eq!(invoke(&args, &mut out, &mut failure), 1);
    assert_eq!(out, [71,72,73]);
    assert_eq!(failure, [{allocation},0,0,94]);
    assert_eq!(accounting::counts(), (1,1,0));
    assert_eq!(accounting::release_calls(), 2);

    failure = [91,92,93,94];
    assert_eq!(invoke(&args, &mut out, &mut failure), 0);
    assert_eq!(out, [2,72,73]);
    assert_eq!(failure, [91,92,93,94]);
    assert_eq!(accounting::counts(), (2,2,0));
    assert_eq!(accounting::release_calls(), 3);
    assert_eq!(accounting::peak_bytes(), {block});
}}"#
            );
            execute_fixture(dir.path(), module, entry, &code);
        })
        .unwrap();
}
fn linked(root: &Path, source: &str) -> Linked {
    let path = root.join("entry.tes");
    fs::write(&path, source).unwrap();
    Project::load(&path).unwrap().link().unwrap()
}

#[test]
fn nested_shared_elements_are_rejected_before_emission() {
    let dir = tempfile::tempdir().unwrap();
    let cases = [
        (
            "main(items) : Seq (Seq Int) → Seq Int ← items[0]\n",
            "[[[1,2]]]",
        ),
        (
            "main(items) : Seq (Map Int Int) → Map Int Int ← items[0]\n",
            "[[[[1,2]]]]",
        ),
        (
            "main(items) : Map Int (Seq Int) → Seq Int ← mapGet(1, items)\n",
            "[[[1,[2,3]]]]",
        ),
        (
            "main(items) : Map Int (Map Int Int) → Map Int Int ← mapGet(1, items)\n",
            "[[[1,[[2,3]]]]]",
        ),
        (
            "main(items) : Seq (Seq String) → Seq String ← items[0]\n",
            r#"[[["nested"]]]"#,
        ),
        (
            "main(items) : Map String (Seq String) → Seq String ← mapGet(\"a\", items)\n",
            r#"[[["a",["nested"]]]]"#,
        ),
        (
            "main(items) : Seq Int → Seq Int ← map(ignored ↦ map(x ↦ x + 1, items), items)[0]\n",
            "[[1,2]]",
        ),
    ];
    for (source, input) in cases {
        let linked = linked(dir.path(), source);
        // First establish that these are valid production programs extracting
        // a value, rather than syntax or type errors that also fail natively.
        linked
            .scalar_plan()
            .unwrap()
            .scalar_plan()
            .run_ordered(input, false, None, true, false)
            .unwrap_or_else(|e| panic!("{source}\n{e:?}"));
        let consume = |_: StorageVerified<'_>, _: FunctionId| {
            panic!("shared element reached a native consumer: {source}")
        };
        for failure in [
            linked.with_native_sequence(consume).unwrap_err(),
            linked.with_native_tables(consume).unwrap_err(),
        ] {
            assert_eq!(failure.class, FailureClass::UnsupportedTarget);
            assert!(
                failure
                    .message
                    .contains("shared element owners are not modeled"),
                "{failure:?}"
            );
            assert_eq!(failure.declaration.unwrap().line, 1);
        }
    }
}

fn execute_fixture(root: &Path, module: Verified<'_>, entry: FunctionId, code: &str) {
    let mut admitted = native_ssa::sequence::admitted(module);
    admitted.extend(native_ssa::text::admitted(module));
    admitted.extend(native_ssa::rows::admitted(module));
    let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu");
    let mut fixture = String::from("#![allow(dead_code)]\n");
    for name in ["sequence_i64_v1", "utf8_v1", "rows_v1"] {
        writeln!(
            fixture,
            "#[path={:?}] mod {name};",
            runtime.join(format!("{name}.rs"))
        )
        .unwrap();
    }
    writeln!(fixture,
        "unsafe extern \"C\" {{ fn tessera_fn_{}(a: *const u64, r: *mut u64, f: *mut u64) -> u32; }}\n\
         fn invoke(args: &[u64], out: &mut [u64; 3], failure: &mut [u64; 4]) -> u32 {{\n\
             unsafe {{ tessera_fn_{}(args.as_ptr(), out.as_mut_ptr(), failure.as_mut_ptr()) }}\n\
         }}\n{code}", entry.0, entry.0,
    ).unwrap();
    run_fixture(root, module, &admitted, fixture);
}

fn reject_returned_loan(checked: StorageVerified<'_>, entry: FunctionId) {
    let mut altered = (*checked.ssa()).clone();
    let body = altered.functions[entry.0].body.as_mut().unwrap();
    let loan = body.blocks[0].params[0];
    let values = body
        .blocks
        .iter_mut()
        .find_map(|block| match &mut block.exit.as_mut().unwrap().term {
            Terminator::Return(values) => Some(values),
            _ => None,
        })
        .unwrap();
    values[0] = loan;
    assert!(matches!(
        altered.verify().unwrap().verify_storage(checked.contracts()).unwrap_err().kind,
        StorageProblem::EscapingView(value) if value == loan
    ));
}

#[test]
fn borrowed_ordered_tables_publish_independent_spans() {
    let dir = tempfile::tempdir().unwrap();
    for ty in ["Map Int Int", "Set Int", "Map String Int"] {
        let linked = linked(dir.path(), &format!("main(items) : {ty} → {ty} ← items\n"));
        linked.with_native_tables(reject_returned_loan).unwrap();
    }
    for (source, schema, rows, words) in [
        (
            "main(items) : Map Int Int → Seq (Int, Int) ← mapEntries(items)\n",
            5,
            "[[7, 23], [-3, 4]]",
            vec![7, 23, -3, 4],
        ),
        (
            "main(items) : Set Int → Seq Int ← setItems(items)\n",
            1,
            "[[7, 0], [-3, 0], [4, 0]]",
            vec![7, -3, 4],
        ),
    ] {
        let linked = linked(dir.path(), source);
        linked.with_native_tables(|checked, entry| {
            let code = format!(r#"
use rows_v1::{{Block, Cell}};
use sequence_i64_v1::{{accounting, nc_seq_i64_release_v1}};
fn main() {{
    let expected: &[i64] = &{words:?};
    let bytes = std::mem::size_of_val(expected);
    let rows = {rows};
    let input = Block::table({schema}, rows.len(), rows.iter().map(|row| row.map(Cell::Word))).unwrap();
    let block = accounting::counts().2;
    let mut out = [71,72,73];
    let mut failure = [91,92,93,94];
    assert_eq!(invoke(&input.handle(), &mut out, &mut failure), 0);
    assert_eq!(out[1..], [expected.len() as u64,73]);
    assert_eq!(failure, [91,92,93,94]);
    drop(input);
    assert_eq!(unsafe {{ std::slice::from_raw_parts(out[0] as *const i64, out[1] as usize) }}, expected);
    assert_eq!(accounting::counts(), (2, 1, bytes));
    assert_eq!(accounting::peak_bytes(), block + bytes);
    assert_eq!(accounting::release_calls(), 1);
    unsafe {{ nc_seq_i64_release_v1(out.as_ptr(), std::ptr::null_mut(), std::ptr::null_mut()); }}
    assert_eq!(accounting::counts(), (2, 2, 0));
    assert_eq!(accounting::release_calls(), 2);
}}"#);
            execute_fixture(dir.path(), checked.ssa(), entry, &code);
        }).unwrap();
    }
}

#[test]
fn sequence_copy_and_checked_exits_have_bounded_owners() {
    let dir = tempfile::tempdir().unwrap();
    let linked = linked(
        dir.path(),
        "main(items, i) : Seq Int × Int → Seq Int ←\n  staged ← map(x ↦ x + 1, items)\n  if staged[i] = 0 then staged else items\n",
    );
    linked
        .with_native_sequence(|checked, entry| {
            let module = checked.ssa();
            let failure_site = |class, operation| {
                module
                    .failure_sites
                    .iter()
                    .position(|site| site.class == class && site.operation == operation)
                    .unwrap()
            };
            let bounds = failure_site(FailureClass::Bounds, "index");
            let copy = failure_site(FailureClass::HostAbort, "sequence result");
            let mut altered = (*module).clone();
            let release = FunctionId(
                altered
                    .functions
                    .iter()
                    .position(|f| f.name == "nc_seq_i64_release_v1")
                    .unwrap(),
            );
            let blocks = &mut altered.functions[entry.0].body.as_mut().unwrap().blocks;
            let cleanup = blocks
                .iter()
                .find_map(|block| match &block.exit.as_ref().unwrap().term {
                    Terminator::Unwind { site, cleanup, .. } if site.0 == bounds => {
                        Some(cleanup.target)
                    }
                    _ => None,
                })
                .unwrap();
            let block = &mut blocks[cleanup.1];
            let before = block.instructions.len();
            block
                .instructions
                .retain(|inst| !matches!(inst.op, Op::Call(id, _) if id == release));
            assert_eq!(block.instructions.len() + 1, before);
            assert!(matches!(
                altered
                    .verify()
                    .unwrap()
                    .verify_storage(checked.contracts())
                    .unwrap_err()
                    .kind,
                StorageProblem::LeakedOwner(_)
            ));
            let code = format!(
                r#"
use sequence_i64_v1::{{accounting, nc_seq_i64_release_v1}};
fn main() {{
    let mut input = vec![4_i64, 8];
    let mut out = [71,72,73];
    let mut failure = [91,92,93,94];
    let mut args = [input.as_ptr() as u64, input.len() as u64, 99];
    assert_eq!(invoke(&args, &mut out, &mut failure), 1);
    assert_eq!(out, [71,72,73]);
    assert_eq!(failure, [{bounds},1,99,94]);
    assert_eq!(accounting::counts(), (1,1,0));
    assert_eq!(accounting::release_calls(), 1);
    assert_eq!(accounting::peak_bytes(), 16);

    args[2] = 0;
    accounting::deny_after(1);
    assert_eq!(invoke(&args, &mut out, &mut failure), 1);
    assert_eq!(out, [71,72,73]);
    assert_eq!(failure, [{copy},0,0,94]);
    assert_eq!(accounting::counts(), (2,2,0));
    // The refused result is an empty owner and has one no-op release.
    assert_eq!(accounting::release_calls(), 3);
    assert_eq!(accounting::peak_bytes(), 16);

    failure = [91,92,93,94];
    assert_eq!(invoke(&args, &mut out, &mut failure), 0);
    assert_eq!(failure, [91,92,93,94]);
    assert_eq!(out[1..], [2,73]);
    assert_ne!(out[0], args[0]);
    assert_eq!(accounting::counts(), (4,3,16));
    assert_eq!(accounting::release_calls(), 4);
    assert_eq!(accounting::peak_bytes(), 32);
    input.fill(0);
    drop(input);
    assert_eq!(unsafe {{ std::slice::from_raw_parts(out[0] as *const i64, 2) }}, &[4,8]);
    unsafe {{ nc_seq_i64_release_v1(out.as_ptr(), std::ptr::null_mut(), std::ptr::null_mut()); }}
    assert_eq!(accounting::counts(), (4,4,0));
    assert_eq!(accounting::release_calls(), 5);
}}"#
            );
            execute_fixture(dir.path(), module, entry, &code);
        })
        .unwrap();
}

#[test]
fn sorted_text_cleanup_releases_the_intermediate_table() {
    let dir = tempfile::tempdir().unwrap();
    let linked = linked(
        dir.path(),
        "main(items) : Map Int Int → String ← serializeSorted(mapInsert(7, 99, items))\n",
    );
    linked.with_native_tables(|checked, entry| {
        let module = checked.ssa();
        let sorted = module.failure_sites.iter().position(|site| {
            site.class == FailureClass::HostAbort && site.operation == "serializeSorted"
        }).unwrap();
        let code = format!(r#"
use sequence_i64_v1::accounting as words;
use utf8_v1::accounting as text;
fn main() {{
    let rows = [[7, 23], [-3, 4]];
    let input = rows_v1::Block::table(5, 2, rows.iter().map(|row| row.map(rows_v1::Cell::Word))).unwrap();
    let args = input.handle();
    let block = words::counts().2;
    let mut out = [71,72,73];
    let mut failure = [91,92,93,94];
    text::deny_next();
    assert_eq!(invoke(&args, &mut out, &mut failure), 1);
    assert_eq!(out, [71,72,73]);
    assert_eq!(failure, [{sorted},0,0,94]);
    assert_eq!(words::counts(), (2,1,block));
    assert_eq!(words::release_calls(), 1);
    assert_eq!(words::peak_bytes(), 2 * block);
    assert_eq!(text::counts(), (0,0));
    assert_eq!(text::release_calls(), 1);
    assert_eq!(text::bytes(), (0,0));

    failure = [91,92,93,94];
    assert_eq!(invoke(&args, &mut out, &mut failure), 0);
    assert_eq!(failure, [91,92,93,94]);
    assert_eq!(words::counts(), (3,2,block));
    assert_eq!(words::release_calls(), 2);
    assert_eq!(words::peak_bytes(), 2 * block);
    let json = b"[[-3,4],[7,99]]";
    assert_eq!(out[1..], [json.len() as u64,73]);
    assert_eq!(text::counts(), (1,0));
    assert_eq!(text::bytes(), (json.len(),json.len()));
    drop(input);
    assert_eq!(words::counts(), (3,3,0));
    assert_eq!(unsafe {{ std::slice::from_raw_parts(out[0] as *const u8, json.len()) }}, json);
    unsafe {{ utf8_v1::nc_utf8_release_v1(out.as_ptr(), std::ptr::null_mut(), std::ptr::null_mut()); }}
    assert_eq!(text::counts(), (1,1));
    assert_eq!(text::release_calls(), 2);
    assert_eq!(text::bytes(), (0,json.len()));
}}"#);
        execute_fixture(dir.path(), module, entry, &code);
    }).unwrap();
}

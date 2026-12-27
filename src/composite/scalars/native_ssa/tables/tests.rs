use super::super::rows::tests;
use crate::modules::Project;
use serde_json::{Value, json};
use std::fs;

/// Compare a program that publishes one value, reading the types of its
/// parameters and result from `main`'s signature.
fn compare(source: &str, cases: &[Value]) {
    let signature = source.split("main(").nth(1).unwrap();
    let signature = signature.split_once(" ←").unwrap().0;
    let (params, result) = signature.split_once(") → ").unwrap();
    // `a: Map Int Int, b: Int`: all but the last type end at the next name.
    let mut params: Vec<_> = params.split(": ").skip(1).collect();
    let last = params.len() - 1;
    for param in &mut params[..last] {
        *param = param.rsplit_once(", ").unwrap().0;
    }
    let result: &'static str = result.to_owned().leak();
    tests::compare(source, &params, &[("⟨result: ", result)], "⟩", cases);
}

#[test]
fn map_reads_and_builds_with_production_order() {
    compare(
        "main(rows: Seq (Int, Int)) → Seq (Int, Int) ← mapEntries(mapFromEntries(rows))\n",
        &[json!([[]]), json!([[[7, 20], [-3, 4], [7, 21], [2, 11]]])],
    );
    let keys = [
        json!([[], 0]),
        json!([[[7, 23], [-3, 4]], 7]),
        json!([[[7, 23], [-3, 4]], 1]),
    ];
    compare(
        "main(table: Map Int Int, key: Int) → Int ← mapGet(key, table)\n",
        &keys,
    );
    compare(
        "use std.collections (mapLookup)\nmain(table: Map Int Int, key: Int) → Int ←\n  match mapLookup(key, table)\n    Some(value) → value\n    None() → -99\n",
        &keys,
    );
}

#[test]
fn replacement_keeps_position_and_reinsert_moves_it() {
    let cases = [
        json!([[], 7]),
        json!([[[7, 23], [-3, 4]], 7]),
        json!([[[7, 23], [-3, 4]], 2]),
    ];
    compare(
        "main(input: Map Int Int, key: Int) → Seq (Int, Int) ← mapEntries(mapInsert(key, 99, input))\n",
        &cases,
    );
    compare(
        "main(input: Map Int Int, key: Int) → Seq (Int, Int) ← mapEntries(mapInsert(key, 99, mapRemove(key, input)))\n",
        &cases,
    );
    compare(
        "main(table: Map I64 Int, key: I64) → Int ←\n  changed ← mapInsert(key, 99, table)\n  mapGet(key + 1, changed)\n",
        &[
            json!([[[7, 23], [-3, 4]], 7]),
            json!([[[7, 23], [8, 4]], 7]),
            json!([[], i64::MAX]),
        ],
    );
}

#[test]
fn sets_and_explicit_sorting_follow_production_semantics() {
    compare(
        "main(items: Seq Int, key: Int) → Seq Int ←\n  initial ← setFromItems(items)\n  setItems(setInsert(key, setRemove(key, initial)))\n",
        &[
            json!([[], 7]),
            json!([[7, -3, 7, 2], 7]),
            json!([[7, -3, 2], 4]),
        ],
    );
    compare(
        "main(items: Set Int, key: Int) → Bool ← containsKey(key, items)\n",
        &[json!([[], 0]), json!([[7, -3], 7]), json!([[7, -3], 1])],
    );
    compare(
        "main(input: Map Int Int) → String ← serializeSorted(mapInsert(7, 99, input))\n",
        &[
            json!([[]]),
            json!([[[7, 23], [-3, i64::MIN], [i64::MAX, 11]]]),
        ],
    );
    compare(
        "main(input: Set Int) → String ← serializeSorted(input)\n",
        &[json!([[]]), json!([[7, -3, i64::MIN, i64::MAX]])],
    );
}

#[test]
fn ordered_pair_index_keeps_source_diagnostics() {
    compare(
        "main(input: Map Int Int, i: Int) → Int ←\n  match mapEntries(input)[i]\n    (key, value) → key + value\n",
        &[
            json!([[], 0]),
            json!([[[7, 23], [-3, 4]], -1]),
            json!([[[7, 23], [-3, 4]], 0]),
            json!([[[7, 23], [-3, 4]], 1]),
            json!([[[7, 23], [-3, 4]], i64::MAX]),
        ],
    );
}

#[test]
fn table_updates_and_iteration_compose_with_owned_results() {
    compare(
        "use std.collections (mapUpdate)\nupdate(previous: Option Int) → Option Int ←\n  match previous\n    Some(value) → if value > 0 then None() else Some(17)\n    None() → Some(19)\nmain(table: Map Int Int, key: Int) → Map Int Int ← mapUpdate(key, update, table)\n",
        &[
            json!([[], 7]),
            json!([[[7, 23], [-3, 4]], 7]),
            json!([[[7, -1], [-3, 4]], 7]),
        ],
    );
    compare(
        "main(input: Set Int, key: Int) → Int ←\n  changed ← setInsert(key, input)\n  sorted ← serializeSorted(changed)\n  fold((state, x) ↦ state × 10 + x, length(sorted), setItems(changed))\n",
        &[json!([[], 7]), json!([[7, -3], 7]), json!([[3, 7], 1])],
    );
}

#[test]
fn keys_without_flat_storage_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("entry.tes");
    fs::write(&file, "main(items: Set Bool) → Int ← length(items)\n").unwrap();
    let linked = Project::load(&file).unwrap().link().unwrap();
    let failure = linked.with_native_tables(|_, _| ()).unwrap_err();
    assert!(failure.message.contains("Set Bool"), "{failure:?}");
}

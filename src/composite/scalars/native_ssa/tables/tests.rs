use super::super::text::tests::run_fixture;
use crate::{
    modules::Project,
    native_ssa::{SiteId, sequence, text},
};
use serde_json::{Value, json};
use std::{fmt::Write, fs, path::Path};

#[derive(Clone, Copy)]
enum Output {
    Scalar,
    Span,
    Text,
}

fn compare(source: &str, cases: &[Value], output: Output) {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("entry.tes");
    fs::write(&entry, source).unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    let reference = linked.scalar_plan().unwrap();
    linked.with_native_tables(|verified, entry| {
        let module = verified.ssa();
        let mut admitted = sequence::admitted(module);
        admitted.extend(text::admitted(module));
        let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu");
        let mut fixture = String::from("#![allow(dead_code)]\n");
        for name in ["sequence_i64_v1", "utf8_v1", "table_i64_v1"] {
            writeln!(fixture, "#[path={:?}] mod {name};", runtime.join(format!("{name}.rs"))).unwrap();
        }
        writeln!(fixture,
            "unsafe extern \"C\" {{ fn tessera_fn_{}(a: *const u64, r: *mut u64, f: *mut u64) -> u32; }}\n\
             fn invoke(args: &[u64], out: &mut [u64; 3], failure: &mut [u64; 4]) -> u32 {{\n\
                 unsafe {{ tessera_fn_{}(args.as_ptr(), out.as_mut_ptr(), failure.as_mut_ptr()) }}\n\
             }}\nfn main() {{", entry.0, entry.0,
        ).unwrap();
        for input in cases {
            writeln!(fixture, "{{ // {input}\nlet mut args = Vec::<u64>::new();").unwrap();
            let inputs = input.as_array().unwrap();
            for (n, input) in inputs.iter().enumerate() {
                if let Some(array) = input.as_array() {
                    let words = flatten(array);
                    writeln!(fixture,
                        "let mut span{n}: Vec<i64> = vec!{words:?}; args.extend([span{n}.as_ptr() as u64, span{n}.len() as u64]);"
                    ).unwrap();
                } else {
                    writeln!(fixture, "args.push({input}i64 as u64);").unwrap();
                }
            }
            fixture.push_str("let before = sequence_i64_v1::accounting::counts(); let utf8 = utf8_v1::accounting::counts(); \
                             let mut out = [71,72,73]; let mut failure = [91,92,93,94];\n");
            match reference.scalar_plan().run_ordered(&input.to_string(), false, None, true, false) {
                Ok((result, warnings)) => {
                    assert!(warnings.is_empty(), "{warnings:?}");
                    let result = result.strip_prefix("⟨result: ").unwrap().strip_suffix('⟩').unwrap();
                    fixture.push_str("assert_eq!(invoke(&args, &mut out, &mut failure), 0); assert_eq!(failure, [91,92,93,94]);\n");
                    for (n, input) in inputs.iter().enumerate() {
                        if input.is_array() {
                            writeln!(fixture, "span{n}.fill(i64::MIN); drop(span{n});").unwrap();
                        }
                    }
                    match output {
                        Output::Scalar => {
                            let bits = match result {
                                "true" => 1,
                                "false" => 0,
                                n => n.parse::<i64>().unwrap() as u64,
                            };
                            writeln!(fixture, "assert_eq!(out, [{bits},72,73]);").unwrap();
                        }
                        Output::Span => {
                            let result = result.strip_prefix("Map ").or_else(|| result.strip_prefix("Set ")).unwrap_or(result);
                            let result = result.replace('(', "[").replace(')', "]");
                            let result: Vec<Value> = serde_json::from_str(&result).unwrap();
                            let expected = flatten(&result);
                            writeln!(fixture,
                                "let expected: &[i64] = &{expected:?}; \
                                 assert_eq!(out[1..], [expected.len() as u64, 73]); \
                                 let actual: &[i64] = if out[1] == 0 {{ &[] }} else {{ unsafe {{ std::slice::from_raw_parts(out[0] as *const i64, out[1] as usize) }} }}; \
                                 assert_eq!(actual, expected); \
                                 unsafe {{ sequence_i64_v1::nc_seq_i64_release_v1(out.as_ptr(), std::ptr::null_mut(), std::ptr::null_mut()); }}").unwrap();
                        }
                        Output::Text => {
                            let expected: String = serde_json::from_str(result).unwrap();
                            writeln!(fixture,
                                "assert_eq!(out[1..], [{},73]); \
                                 let actual = unsafe {{ std::slice::from_raw_parts(out[0] as *const u8, out[1] as usize) }}; \
                                 assert_eq!(actual, {:?}); \
                                 unsafe {{ utf8_v1::nc_utf8_release_v1(out.as_ptr(), std::ptr::null_mut(), std::ptr::null_mut()); }}",
                                 expected.len(), expected.as_bytes()).unwrap();
                        }
                    }
                }
                Err(failure) => {
                    let expected = linked.execution_failure(failure);
                    let lane = (expected.class == crate::FailureClass::Bounds)
                        .then(|| inputs.last().unwrap().as_i64().unwrap() as u64);
                    let site = (0..module.failure_sites.len()).find(|&site| {
                        linked.native_sequence_failure(module, SiteId(site), lane).as_ref() == Some(&expected)
                    }).unwrap_or_else(|| panic!("{expected:?}\n{}", module.dump(None)));
                    writeln!(fixture, "assert_eq!(invoke(&args, &mut out, &mut failure), 1); \
                      assert_eq!(out, [71,72,73]); assert_eq!(failure, [{site},{},{},94]);",
                      u64::from(lane.is_some()), lane.unwrap_or(0)).unwrap();
                }
            }
            fixture.push_str("let after = sequence_i64_v1::accounting::counts(); \
                               assert_eq!(after.0-before.0, after.1-before.1); assert_eq!(after.2,before.2); \
                               let text_after = utf8_v1::accounting::counts(); \
                               assert_eq!(text_after.0-utf8.0,text_after.1-utf8.1);\n}\n");
        }
        fixture.push_str("}\n");
        run_fixture(dir.path(), module, &admitted, fixture);
    }).unwrap_or_else(|failure| panic!("{source}\n{failure:?}"));
}

fn flatten(values: &[Value]) -> Vec<i64> {
    values
        .iter()
        .flat_map(|value| {
            if let Some(pair) = value.as_array() {
                [pair[0].as_i64().unwrap(), pair[1].as_i64().unwrap()]
                    .into_iter()
                    .take(2)
            } else {
                [value.as_i64().unwrap(), 0].into_iter().take(1)
            }
        })
        .collect()
}

#[test]
fn map_reads_and_builds_with_production_order() {
    compare(
        "main(rows) : Seq (Int, Int) → Seq (Int, Int) ← mapEntries(mapFromEntries(rows))\n",
        &[json!([[]]), json!([[[7, 20], [-3, 4], [7, 21], [2, 11]]])],
        Output::Span,
    );
    let keys = [
        json!([[], 0]),
        json!([[[7, 23], [-3, 4]], 7]),
        json!([[[7, 23], [-3, 4]], 1]),
    ];
    compare(
        "main(table, key) : Map Int Int × Int → Int ← mapGet(key, table)\n",
        &keys,
        Output::Scalar,
    );
    compare(
        "use std.collections (mapLookup)\nmain(table, key) : Map Int Int × Int → Int ←\n  match mapLookup(key, table)\n    Some(value) → value\n    None() → -99\n",
        &keys,
        Output::Scalar,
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
        "main(input, key) : Map Int Int × Int → Seq (Int, Int) ← mapEntries(mapInsert(key, 99, input))\n",
        &cases,
        Output::Span,
    );
    compare(
        "main(input, key) : Map Int Int × Int → Seq (Int, Int) ← mapEntries(mapInsert(key, 99, mapRemove(key, input)))\n",
        &cases,
        Output::Span,
    );
    compare(
        "main(table, key) : Map Int Int × Int → Int ←\n  changed ← mapInsert(key, 99, table)\n  mapGet(key + 1, changed)\n",
        &[
            json!([[[7, 23], [-3, 4]], 7]),
            json!([[[7, 23], [8, 4]], 7]),
            json!([[], i64::MAX]),
        ],
        Output::Scalar,
    );
}

#[test]
fn sets_and_explicit_sorting_follow_production_semantics() {
    compare(
        "main(items, key) : Seq Int × Int → Seq Int ←\n  initial ← setFromItems(items)\n  setItems(setInsert(key, setRemove(key, initial)))\n",
        &[
            json!([[], 7]),
            json!([[7, -3, 7, 2], 7]),
            json!([[7, -3, 2], 4]),
        ],
        Output::Span,
    );
    compare(
        "main(items, key) : Set Int × Int → Bool ← containsKey(key, items)\n",
        &[json!([[], 0]), json!([[7, -3], 7]), json!([[7, -3], 1])],
        Output::Scalar,
    );
    compare(
        "main(input) : Map Int Int → String ← serializeSorted(mapInsert(7, 99, input))\n",
        &[
            json!([[]]),
            json!([[[7, 23], [-3, i64::MIN], [i64::MAX, 11]]]),
        ],
        Output::Text,
    );
    compare(
        "main(input) : Set Int → String ← serializeSorted(input)\n",
        &[json!([[]]), json!([[7, -3, i64::MIN, i64::MAX]])],
        Output::Text,
    );
}

#[test]
fn ordered_pair_index_keeps_source_diagnostics() {
    compare(
        "main(input, i) : Map Int Int × Int → Int ←\n  match mapEntries(input)[i]\n    (key, value) → key + value\n",
        &[
            json!([[], 0]),
            json!([[[7, 23], [-3, 4]], -1]),
            json!([[[7, 23], [-3, 4]], 0]),
            json!([[[7, 23], [-3, 4]], 1]),
            json!([[[7, 23], [-3, 4]], i64::MAX]),
        ],
        Output::Scalar,
    );
}

#[test]
fn table_updates_and_iteration_compose_with_owned_results() {
    compare(
        "use std.collections (mapUpdate)\nupdate(previous) : Option Int → Option Int ←\n  match previous\n    Some(value) → if value > 0 then None() else Some(17)\n    None() → Some(19)\nmain(table, key) : Map Int Int × Int → Map Int Int ← mapUpdate(key, update, table)\n",
        &[
            json!([[], 7]),
            json!([[[7, 23], [-3, 4]], 7]),
            json!([[[7, -1], [-3, 4]], 7]),
        ],
        Output::Span,
    );
    compare(
        "main(input, key) : Set Int × Int → Int ←\n  changed ← setInsert(key, input)\n  sorted ← serializeSorted(changed)\n  fold((state, x) ↦ state × 10 + x, length(sorted), setItems(changed))\n",
        &[json!([[], 7]), json!([[7, -3], 7]), json!([[3, 7], 1])],
        Output::Scalar,
    );
}

#[test]
fn retained_keys_are_refused_until_their_lifetimes_can_be_verified() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("entry.tes");
    fs::write(&file, "main(items) : Set String → Int ← length(items)\n").unwrap();
    let linked = Project::load(&file).unwrap().link().unwrap();
    let failure = linked.with_native_tables(|_, _| ()).unwrap_err();
    assert!(failure.message.contains("Set String"), "{failure:?}");
}

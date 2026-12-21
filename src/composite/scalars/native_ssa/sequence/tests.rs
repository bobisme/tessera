use crate::{
    FailureClass,
    modules::{Linked, Project},
    native_ssa::{SiteId, sequence},
};
use serde_json::{Value, json};
use std::{fmt::Write, fs, path::Path};

use super::super::text::tests::run_fixture;

fn link(root: &Path, source: &str) -> Linked {
    let entry = root.join("entry.tes");
    fs::write(&entry, source).unwrap();
    Project::load(&entry).unwrap().link().unwrap()
}

fn compare(source: &str, cases: &[Value], sequence_result: bool) {
    let dir = tempfile::tempdir().unwrap();
    let linked = link(dir.path(), source);
    let reference = linked.scalar_plan().unwrap();
    linked.with_native_sequence(|verified, entry| {
        let module = verified.ssa();
        let admitted = sequence::admitted(module);
        let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/sequence_i64_v1.rs");
        let mut fixture = format!(
            "#![allow(dead_code)]\n#[path={runtime:?}] mod runtime;\n\
             unsafe extern \"C\" {{ fn tessera_fn_{}(a: *const u64, r: *mut u64, f: *mut u64) -> u32; }}\n\
             fn invoke(args: &[u64], out: &mut [u64; 3], failure: &mut [u64; 4]) -> u32 {{\n\
                 unsafe {{ tessera_fn_{}(args.as_ptr(), out.as_mut_ptr(), failure.as_mut_ptr()) }}\n\
             }}\nfn main() {{\n", entry.0, entry.0,
        );
        for input in cases {
            writeln!(fixture, "{{ // {input}\nlet mut args = Vec::<u64>::new();").unwrap();
            let inputs = input.as_array().unwrap();
            for (n, input) in inputs.iter().enumerate() {
                if input.is_array() {
                    writeln!(fixture, "let mut input{n}: Vec<i64> = vec!{input}; args.extend([input{n}.as_ptr() as u64, input{n}.len() as u64]);").unwrap();
                } else {
                    writeln!(fixture, "args.push({input}i64 as u64);").unwrap();
                }
            }
            fixture.push_str("let before = runtime::accounting::counts(); let mut out = [71,72,73]; let mut failure = [91,92,93,94];\n");
            let result = reference.scalar_plan().run_ordered(&input.to_string(), false, None, true, false);
            match result {
                Ok((output, warnings)) => {
                    assert!(warnings.is_empty(), "{warnings:?}");
                    let output = output.strip_prefix("⟨result: ").unwrap().strip_suffix('⟩').unwrap();
                    fixture.push_str("assert_eq!(invoke(&args, &mut out, &mut failure), 0); assert_eq!(failure, [91,92,93,94]);\n");
                    if sequence_result {
                        for (n, input) in inputs.iter().enumerate() {
                            if input.is_array() {
                                writeln!(fixture, "input{n}.fill(i64::MIN); drop(input{n});").unwrap();
                            }
                        }
                        writeln!(fixture,
                            "let expected: &[i64] = &{output}; \
                             assert_eq!(out[1..], [expected.len() as u64, 73]); \
                             let actual: &[i64] = if out[1] == 0 {{ &[] }} else {{ unsafe {{ std::slice::from_raw_parts(out[0] as *const i64, out[1] as usize) }} }}; \
                             assert_eq!(actual, expected); \
                             assert_eq!(runtime::accounting::counts().2, before.2 + 8 * expected.len()); \
                             unsafe {{ runtime::nc_seq_i64_release_v1(out.as_ptr(), std::ptr::null_mut(), std::ptr::null_mut()); }}").unwrap();
                    } else {
                        writeln!(fixture, "assert_eq!(out, [{output}i64 as u64,72,73]);").unwrap();
                    }
                }
                Err(failure) => {
                    let expected = linked.execution_failure(failure);
                    let lane = (expected.class == FailureClass::Bounds)
                        .then(|| inputs.last().unwrap().as_i64().unwrap() as u64);
                    let site = (0..module.failure_sites.len())
                        .find(|&site| linked.native_sequence_failure(module, SiteId(site), lane).as_ref() == Some(&expected))
                        .unwrap_or_else(|| panic!("{expected:?}\n{}", module.dump(None)));
                    writeln!(fixture, "assert_eq!(invoke(&args, &mut out, &mut failure), 1); assert_eq!(out, [71,72,73]); assert_eq!(failure, [{site},{},{},94]);",
                        u64::from(lane.is_some()), lane.unwrap_or(0)).unwrap();
                }
            }
            fixture.push_str("let after = runtime::accounting::counts(); assert_eq!(after.0 - before.0, after.1 - before.1); assert_eq!(after.2, before.2);\n}\n");
        }
        if sequence_result {
            let (site, _) = module.failure_sites.iter().enumerate()
                .find(|(_, site)| site.class == FailureClass::HostAbort).unwrap();
            writeln!(fixture, "{{ let before = runtime::accounting::counts(); runtime::accounting::deny_next(); \
                let input = [1_i64]; let mut out = [71,72,73]; let mut failure = [91,92,93,94]; \
                assert_eq!(invoke(&[input.as_ptr() as u64,1], &mut out, &mut failure), 1); \
                assert_eq!(out, [71,72,73]); assert_eq!(failure, [{site},0,0,94]); \
                assert_eq!(runtime::accounting::counts(), before); }}").unwrap();
        }
        fixture.push_str("}\n");
        run_fixture(dir.path(), module, &admitted, fixture);
    }).unwrap_or_else(|failure| panic!("{source}\n{failure:?}"));
}

#[test]
fn production_get_and_checked_index() {
    let cases = [
        json!([[], 0]),
        json!([[7, -6], i64::MIN]),
        json!([[7, -6], -1]),
        json!([[7, -6], 0]),
        json!([[7, -6], 1]),
        json!([[7, -6], 2]),
        json!([[7, -6], i64::MAX]),
    ];
    compare(
        "use std.seq (get as lookup)\nmain(items, i) : Seq Int × Int → Int ←\n  match lookup(i, items)\n    Some(value) → value\n    None() → -99\n",
        &cases,
        false,
    );
    compare(
        "main(items, i) : Seq Int × Int → Int ← items[i]\n",
        &cases,
        false,
    );
}

#[test]
fn map_and_fold_run_callbacks_in_source_order() {
    compare(
        "bump(x) : Int → Int ← if x < 0 then quotient(1, x + 1) else x + 1\nmain(items) : Seq Int → Seq Int ← map(bump, items)\n",
        &[
            json!([[]]),
            json!([[3, -2, 0, 9]]),
            json!([[0, -1, i64::MAX]]),
            json!([[0, i64::MAX, -1]]),
        ],
        true,
    );
    compare(
        "main(items, seed) : Seq Int × Int → Int ← fold((state, item) ↦ state × 10 + item, seed, items)\n",
        &[
            json!([[], i64::MAX]),
            json!([[1, 2, 3], 0]),
            json!([[2, 1, 3], 0]),
            json!([[0, 1], i64::MAX]),
        ],
        false,
    );
}

#[test]
fn loans_publish_independent_sequences_and_map_feeds_fold() {
    compare(
        "main(items) : Seq Int → Seq Int ← items\n",
        &[json!([[]]), json!([[2, 3, 4]])],
        true,
    );
    compare(
        "main(items) : Seq Int → Seq Int ←\n  if length(items) > 0 then map(x ↦ x × 2, items) else items\n",
        &[json!([[]]), json!([[0, 1, 2]]), json!([[i64::MAX]])],
        true,
    );
    compare(
        "main(items) : Seq Int → Int ←\n  mapped ← map(x ↦ x + 1, items)\n  fold((state, x) ↦ state + x, 0, mapped)\n",
        &[json!([[]]), json!([[1, 2, 3]]), json!([[i64::MAX - 1, 0]])],
        false,
    );
    compare(
        "main(items) : Seq Int → Int ←\n  first ← map(x ↦ x + 1, items)\n  second ← map(x ↦ x × 2, first)\n  fold((state, x) ↦ state + x, 0, second) + length(first)\n",
        &[json!([[]]), json!([[0, 1, 2]]), json!([[i64::MAX / 2]])],
        false,
    );
}

#[test]
fn capture_and_non_int_admission_fail_at_the_source_boundary() {
    let dir = tempfile::tempdir().unwrap();
    let linked = link(
        dir.path(),
        "main(items, delta) : Seq Int × Int → Seq Int ← map(x ↦ x + delta, items)\n",
    );
    let error = linked.with_native_sequence(|_, _| ()).unwrap_err();
    assert!(error.message.contains("capture-free"), "{error:?}");
    let linked = link(
        dir.path(),
        "main(items) : Seq String → Int ← length(items)\n",
    );
    let error = linked.with_native_sequence(|_, _| ()).unwrap_err();
    assert!(error.message.contains("Seq String"), "{error:?}");
}

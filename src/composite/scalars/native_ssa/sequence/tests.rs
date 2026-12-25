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
    compare_with_denial(
        source,
        cases,
        sequence_result,
        sequence_result.then(|| json!([[1]])),
    );
}

fn arguments(fixture: &mut String, inputs: &[Value]) {
    fixture.push_str("let mut args = Vec::<u64>::new();\n");
    for (n, input) in inputs.iter().enumerate() {
        if input.is_array() {
            writeln!(fixture, "let mut input{n}: Vec<i64> = vec!{input}; args.extend([input{n}.as_ptr() as u64, input{n}.len() as u64]);").unwrap();
        } else {
            writeln!(fixture, "args.push({input}i64 as u64);").unwrap();
        }
    }
}

/// The integers a dynamic diagnostic mentions, in message order.
pub(in super::super) fn lanes(expected: &crate::ExecutionFailure) -> Vec<u64> {
    let dynamic = ["index ", "offset ", "slice ", "filter mask "]
        .iter()
        .any(|prefix| expected.message.starts_with(prefix));
    expected
        .message
        .split(|c: char| c != '-' && !c.is_ascii_digit())
        .filter_map(|word| word.parse::<i64>().ok())
        .filter(|_| dynamic)
        .map(|lane| lane as u64)
        .collect()
}

/// The four guarded failure words; only two lanes write the fourth.
pub(in super::super) fn failure_words(site: usize, lanes: &[u64]) -> String {
    let first = lanes.first().copied().unwrap_or(0);
    let second = lanes.get(1).copied().unwrap_or(94);
    format!("[{site},{},{first},{second}]", lanes.len())
}

/// Compare every case with the interpreter on both emitters. With `deny`,
/// refuse each successive runtime allocation of that successful case in
/// turn: each refusal must report a host-abort site and release every owner.
fn compare_with_denial(source: &str, cases: &[Value], sequence_result: bool, deny: Option<Value>) {
    let dir = tempfile::tempdir().unwrap();
    let linked = link(dir.path(), source);
    let reference = linked.scalar_plan().unwrap();
    linked.with_native_sequence(|verified, entry| {
        let module = verified.ssa();
        let admitted = sequence::admitted(module);
        let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/sequence_i64_v1.rs");
        let mut fixture = format!(
            "#![allow(dead_code, unused_mut)]\n#[path={runtime:?}] mod runtime;\n\
             unsafe extern \"C\" {{ fn tessera_fn_{}(a: *const u64, r: *mut u64, f: *mut u64) -> u32; }}\n\
             fn invoke(args: &[u64], out: &mut [u64; 3], failure: &mut [u64; 4]) -> u32 {{\n\
                 unsafe {{ tessera_fn_{}(args.as_ptr(), out.as_mut_ptr(), failure.as_mut_ptr()) }}\n\
             }}\nfn main() {{\n", entry.0, entry.0,
        );
        for input in cases {
            writeln!(fixture, "{{ // {input}").unwrap();
            let inputs = input.as_array().unwrap();
            arguments(&mut fixture, inputs);
            fixture.push_str("let before = runtime::accounting::counts(); let mut out = [71,72,73]; let mut failure = [91,92,93,94];\n");
            // Scalar-only signatures read whitespace-separated words.
            let text = if inputs.iter().any(Value::is_array) {
                input.to_string()
            } else {
                inputs.iter().map(Value::to_string).collect::<Vec<_>>().join(" ")
            };
            let result = reference.scalar_plan().run_ordered(&text, false, None, true, false);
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
                    let lanes = lanes(&expected);
                    let site = (0..module.failure_sites.len())
                        .find(|&site| linked.native_sequence_failure(module, SiteId(site), &lanes).as_ref() == Some(&expected))
                        .unwrap_or_else(|| panic!("{expected:?}\n{}", module.dump(None)));
                    writeln!(fixture, "assert_eq!(invoke(&args, &mut out, &mut failure), 1); assert_eq!(out, [71,72,73]); assert_eq!(failure, {});",
                        failure_words(site, &lanes)).unwrap();
                }
            }
            fixture.push_str("let after = runtime::accounting::counts(); assert_eq!(after.0 - before.0, after.1 - before.1); assert_eq!(after.2, before.2);\n}\n");
        }
        if let Some(input) = deny {
            let aborts: Vec<_> = module.failure_sites.iter().enumerate()
                .filter(|(_, site)| site.class == FailureClass::HostAbort)
                .map(|(index, _)| index.to_string())
                .collect();
            assert!(!aborts.is_empty());
            fixture.push_str("{\n");
            arguments(&mut fixture, input.as_array().unwrap());
            writeln!(fixture, "let aborts = [{}];\n\
                let start = runtime::accounting::counts(); let mut out = [71,72,73]; let mut failure = [91,92,93,94];\n\
                assert_eq!(invoke(&args, &mut out, &mut failure), 0);\n\
                let attempts = runtime::accounting::counts().0 - start.0; assert!(attempts > 0);\n\
                if {sequence_result} && out[1] != 0 {{ unsafe {{ runtime::nc_seq_i64_release_v1(out.as_ptr(), std::ptr::null_mut(), std::ptr::null_mut()); }} }}\n\
                for allowed in 0..attempts {{\n\
                    let before = runtime::accounting::counts(); runtime::accounting::deny_after(allowed);\n\
                    let mut out = [71,72,73]; let mut failure = [91,92,93,94];\n\
                    assert_eq!(invoke(&args, &mut out, &mut failure), 1, \"denied allocation {{allowed}}\");\n\
                    assert_eq!(out, [71,72,73]); assert!(aborts.contains(&failure[0]), \"{{failure:?}}\"); assert_eq!(failure[1..], [0,0,94]);\n\
                    let after = runtime::accounting::counts(); assert_eq!(after.0 - before.0, allowed);\n\
                    assert_eq!(after.0 - before.0, after.1 - before.1); assert_eq!(after.2, before.2);\n\
                }}\n}}", aborts.join(",")).unwrap();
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
        "bump(x) : I64 → I64 ← if x < 0 then quotient(1, x + 1) else x + 1\nmain(items) : Seq I64 → Seq I64 ← map(bump, items)\n",
        &[
            json!([[]]),
            json!([[3, -2, 0, 9]]),
            json!([[0, -1, i64::MAX]]),
            json!([[0, i64::MAX, -1]]),
        ],
        true,
    );
    compare(
        "main(items, seed) : Seq I64 × I64 → I64 ← fold((state, item) ↦ state × 10 + item, seed, items)\n",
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
        "main(items) : Seq I64 → Seq I64 ← items\n",
        &[json!([[]]), json!([[2, 3, 4]])],
        true,
    );
    compare(
        "main(items) : Seq I64 → Seq I64 ←\n  if length(items) > 0 then map(x ↦ x × 2, items) else items\n",
        &[json!([[]]), json!([[0, 1, 2]]), json!([[i64::MAX]])],
        true,
    );
    compare(
        "main(items) : Seq I64 → I64 ←\n  mapped ← map(x ↦ x + 1, items)\n  fold((state, x) ↦ state + x, 0, mapped)\n",
        &[json!([[]]), json!([[1, 2, 3]]), json!([[i64::MAX - 1, 0]])],
        false,
    );
    compare(
        "main(items) : Seq I64 → I64 ←\n  first ← map(x ↦ x + 1, items)\n  second ← map(x ↦ x × 2, first)\n  fold((state, x) ↦ state + x, 0, second) + toI64(length(first))\n",
        &[json!([[]]), json!([[0, 1, 2]]), json!([[i64::MAX / 2]])],
        false,
    );
}

#[test]
fn unadmitted_captures_and_non_int_admission_fail_at_the_source_boundary() {
    let dir = tempfile::tempdir().unwrap();
    let linked = link(
        dir.path(),
        "use std.seq as seq\nbump(found, x) ←\n  match found\n    Some(v) → x + v\n    None() → x\nmain(items, k) : Seq Int × Int → Seq Int ←\n  found ← seq.get(k, items)\n  map(x ↦ bump(found, x), items)\n",
    );
    let error = linked.with_native_sequence(|_, _| ()).unwrap_err();
    assert!(
        error
            .message
            .contains("may capture only primitive scalars and Seq Int values"),
        "{error:?}"
    );
    let linked = link(
        dir.path(),
        "main(items) : Seq String → Int ← length(items)\n",
    );
    let error = linked.with_native_sequence(|_, _| ()).unwrap_err();
    assert!(error.message.contains("Seq String"), "{error:?}");
}

#[test]
fn typed_literals_publish_checked_owned_storage() {
    compare_with_denial(
        "main(x) : I64 → Seq I64 ← [1, x, -3]\n",
        &[json!([0]), json!([i64::MIN]), json!([i64::MAX])],
        true,
        Some(json!([5])),
    );
    // An empty literal owns no storage and allocates nothing to refuse.
    compare_with_denial("main(x) : I64 → Seq I64 ← []\n", &[json!([0])], true, None);
    // A literal feeds an ordered fold; it never reaches the boundary.
    compare(
        "main(x) : I64 → I64 ← fold((state, item) ↦ state × 10 + item, 0, [x, 2, 3])\n",
        &[json!([1]), json!([i64::MAX])],
        false,
    );
}

#[test]
fn captured_scalars_and_sequences_in_ordered_callbacks() {
    compare_with_denial(
        "main(items, delta) : Seq I64 × I64 → Seq I64 ← map(x ↦ x + delta, items)\n",
        &[
            json!([[], 1]),
            json!([[1, 2, 3], -4]),
            json!([[0, 1], i64::MAX]),
        ],
        true,
        Some(json!([[1, 2], 3])),
    );
    compare(
        "main(items, k) : Seq I64 × I64 → I64 ← fold((total, x) ↦ total + x × k + toI64(length(items)), 0, items)\n",
        &[
            json!([[], 2]),
            json!([[1, 2, 3], 2]),
            json!([[1, i64::MAX], 2]),
        ],
        false,
    );
}

#[test]
fn nested_ordered_loops_keep_captured_owners_live() {
    let cases = [
        json!([[], []]),
        json!([[1, 2], [3, 4]]),
        json!([[1, 2], []]),
        json!([[7], [i64::MAX, 0]]),
    ];
    compare_with_denial(
        "main(xs, ys) : Seq I64 × Seq I64 → Seq I64 ← map(x ↦ fold((s, y) ↦ s + x × y, 0, ys), xs)\n",
        &cases,
        true,
        Some(json!([[1, 2], [3]])),
    );
    // The inner loop reads an owner allocated before the outer loop.
    compare_with_denial(
        "use std.seq as seq\nmain(xs, ys) : Seq I64 × Seq I64 → Seq I64 ←\n  both ← seq.append(xs, ys)\n  scan((t, x) ↦ fold((s, y) ↦ s + x × y, t, both), toI64(length(both)), both)\n",
        &cases,
        true,
        Some(json!([[1, 2], [3]])),
    );
}

#[test]
fn scans_emit_each_state_in_order_with_first_failure() {
    let cases = [
        json!([[]]),
        json!([[1, 2, 3]]),
        json!([[-5, 0, 7]]),
        json!([[i64::MAX, 1]]),
        json!([[1, i64::MAX, -1]]),
    ];
    compare_with_denial(
        "use std.seq as seq\nmain(xs) : Seq I64 → Seq I64 ← seq.scanAfter((total, x) ↦ total + x, 100, xs)\n",
        &cases,
        true,
        Some(json!([[1, 2]])),
    );
    compare_with_denial(
        "use std.seq as seq\nmain(xs) : Seq I64 → Seq I64 ← seq.scanWithSeed((total, x) ↦ total + x, 100, xs)\n",
        &cases,
        true,
        Some(json!([[1, 2]])),
    );
    // A later checked division reports its own site after earlier states.
    compare(
        "main(xs, seed) : Seq I64 × I64 → Seq I64 ← scan((total, x) ↦ quotient(total, x), seed, xs)\n",
        &[
            json!([[2, 5], 100]),
            json!([[2, 0, 5], 100]),
            json!([[-1], i64::MIN]),
        ],
        true,
    );
}

#[test]
fn append_and_concat_copy_parts_in_order() {
    let pairs = [
        json!([[], []]),
        json!([[1, 2], []]),
        json!([[], [3]]),
        json!([[1, 2], [3, i64::MIN]]),
    ];
    compare_with_denial(
        "use std.seq as seq\nmain(xs, ys) : Seq I64 × Seq I64 → Seq I64 ← seq.append(xs, ys)\n",
        &pairs,
        true,
        Some(json!([[1], [2]])),
    );
    compare_with_denial(
        "use std.seq as seq\nparts(a, b) : Seq I64 × Seq I64 → Seq (Seq I64) ← [a, b, a]\nmain(xs, ys) : Seq I64 × Seq I64 → Seq I64 ← seq.concat(parts(xs, ys))\n",
        &pairs,
        true,
        Some(json!([[1], [2]])),
    );
    // The selecting callback runs once per item in each pass; the first
    // division by zero is reported before any copy.
    compare(
        "use std.seq as seq\nmain(xs, ys) : Seq I64 × Seq I64 → Seq I64 ← seq.concat(map(x ↦ if quotient(12, x) > 3 then xs else ys, xs))\n",
        &[
            json!([[], [9]]),
            json!([[1, 6], [9]]),
            json!([[1, 0, 6], [9]]),
            json!([[-2], []]),
        ],
        true,
    );
    // Concatenated owners feed an ordered fold without publication.
    compare(
        "use std.seq as seq\nmain(xs, ys) : Seq I64 × Seq I64 → I64 ←\n  fold((total, x) ↦ total × 10 + x, 0, seq.append(seq.scanAfter((t, x) ↦ t + x, 0, xs), ys))\n",
        &[
            json!([[], []]),
            json!([[1, 2], [3]]),
            json!([[i64::MAX], [1]]),
        ],
        false,
    );
}

#[test]
fn indexed_transforms_match_the_interpreter() {
    compare_with_denial(
        "use std.seq as seq\nmain(xs) : Seq I64 → Seq I64 ← seq.mapIndexed((i, x) ↦ toI64(i) × 10 + x, xs)\n",
        &[
            json!([[]]),
            json!([[5, 6, 7]]),
            json!([[i64::MAX, 0]]),
            json!([[0, i64::MAX]]),
        ],
        true,
        Some(json!([[1, 2]])),
    );
    // std.seq.set's replacement, without its Option publication.
    compare(
        "use std.seq as seq\nmain(xs, k) : Seq Int × Int → Seq Int ← seq.mapIndexed((i, x) ↦ if i = k then 9 else x, xs)\n",
        &[
            json!([[], 0]),
            json!([[1, 2, 3], 1]),
            json!([[1, 2, 3], -1]),
            json!([[1, 2, 3], 3]),
        ],
        true,
    );
}

#[test]
fn nested_values_refuse_outside_one_fused_concat() {
    let dir = tempfile::tempdir().unwrap();
    for source in [
        "main(xs) : Seq Int → Int ← length(map(x ↦ xs, xs))\n",
        "use std.seq as seq\nmain(xs) : Seq Int → Int ←\n  parts ← map(x ↦ xs, xs)\n  length(seq.concat(parts)) + length(parts)\n",
    ] {
        let linked = link(dir.path(), source);
        let error = linked.with_native_sequence(|_, _| ()).unwrap_err();
        assert!(
            error
                .message
                .contains("nested Seq Int values are admitted only as the operand of concatSeq"),
            "{source}\n{error:?}"
        );
    }
    for source in [
        "main(xs) : Seq Int → Seq (Seq Int) ← map(x ↦ xs, xs)\n",
        "use std.seq as seq\nmain(xs, w) : Seq Int × Int → Result (Seq (Seq Int)) Int ← seq.windows(w, xs)\n",
        "main(xs) : Seq Int → Seq Bool ← map(x ↦ x > 0, xs)\n",
        "main(xs) : Seq Int → (Seq Bool, Int) ← (map(x ↦ x > 0, xs), length(xs))\n",
        "main(xs) : Seq Bool → Int ← length(xs)\n",
    ] {
        let linked = link(dir.path(), source);
        assert!(linked.with_native_sequence(|_, _| ()).is_err(), "{source}");
    }
}

#[test]
fn flattened_parts_keep_first_failure_order_before_later_steps() {
    // The parts fail before a later overflow, although concatSeq comes last.
    compare(
        "use std.seq as seq\nmain(xs, d) : Seq I64 × I64 → I64 ←\n  parts ← map(x ↦ if quotient(12, x) > 3 then xs else xs, xs)\n  later ← 9223372036854775807 + d\n  toI64(length(seq.concat(parts))) + later\n",
        &[
            json!([[1, 2], -9]),
            json!([[1, 0], -9]),
            json!([[1, 0], 1]),
            json!([[1, 2], 1]),
        ],
        false,
    );
    // The parts fail even when the selected branch never reads them.
    compare_with_denial(
        "use std.seq as seq\nmain(xs, c) : Seq I64 × I64 → Seq I64 ←\n  parts ← map(x ↦ if quotient(12, x) > 3 then xs else xs, xs)\n  if c > 0 then seq.concat(parts) else xs\n",
        &[
            json!([[1, 2], 1]),
            json!([[1, 0], 0]),
            json!([[1, 0], 1]),
            json!([[], 1]),
        ],
        true,
        Some(json!([[1, 2], 1])),
    );
    // Parts of static extent run each callback once, in source order.
    compare_with_denial(
        "use std.seq as seq\npart(x) : I64 → Seq I64 ← [x, quotient(6, x), x + 1]\nmain(xs) : Seq I64 → Seq I64 ← seq.concat(map(part, xs))\n",
        &[
            json!([[]]),
            json!([[1, 2]]),
            json!([[3, 0, i64::MAX]]),
            json!([[i64::MAX, 0]]),
        ],
        true,
        Some(json!([[1, 2]])),
    );
}

#[test]
fn slices_and_filters_report_the_interpreters_operands() {
    let source =
        "main(xs, a, b) : Seq I64 × Int × Int → Seq I64 ← slice(a, b, map(x ↦ x + 1, xs))\n";
    compare_with_denial(
        source,
        &[
            json!([[1, 2, 3], 0, 3]),
            json!([[1, 2, 3], 1, 2]),
            json!([[1, 2, 3], 3, 3]),
            json!([[], 0, 0]),
            json!([[1, 2, 3], 2, 1]),
            json!([[1, 2, 3], 1, 4]),
            json!([[1, 2, 3], 4, 4]),
            json!([[1, 2, 3], -1, -2]),
            json!([[1, 2, 3], 9, -2]),
            json!([[1], i64::MIN, i64::MAX]),
            json!([[1], i64::MAX, i64::MAX]),
            // The mapped source fails before either endpoint is checked.
            json!([[i64::MAX], -1, 0]),
        ],
        true,
        Some(json!([[1, 2, 3], 0, 2])),
    );
    compare_with_denial(
        "main(xs, ys) : Seq I64 × Seq I64 → Seq I64 ← filter(map(y ↦ quotient(4, y) > 0, ys), xs)\n",
        &[
            json!([[], []]),
            json!([[1, 2, 3], [1, -1, 2]]),
            json!([[1, 2, 3], [9, 9, 9]]),
            json!([[1, 2, 3], [1]]),
            json!([[1], [1, 1]]),
            // The mask fails before the length mismatch.
            json!([[1], [1, 0]]),
        ],
        true,
        Some(json!([[1, 2], [1, 1]])),
    );
}

#[test]
fn conditional_owners_join_and_release_their_temporaries() {
    let cases = [
        json!([[], []]),
        json!([[1, 2], []]),
        json!([[], [3, 4]]),
        json!([[1, 2], [3]]),
        json!([[1, 0], [0]]),
        json!([[i64::MAX, 0], [0]]),
    ];
    for source in [
        // One arm allocates, the other borrows; both leave one owner.
        "use std.seq as seq\nmain(xs, ys) : Seq I64 × Seq I64 → Seq I64 ←\n  a ← if length(xs) > 1 then map(x ↦ quotient(6, x), xs) else ys\n  b ← if length(ys) > 1 then seq.append(a, ys) else map(z ↦ z + 1, a)\n  seq.append(a, b)\n",
        // Two arms publish their owners in opposite acquisition order.
        "use std.seq as seq\nmain(xs, ys) : Seq I64 × Seq I64 → Seq I64 ←\n  a ← map(x ↦ x + 1, xs)\n  p ← match length(ys)\n    0 → (map(x ↦ x - 1, xs), a)\n    1 → seq.partition(x ↦ quotient(6, x) > 1, xs)\n    _ → (a, ys)\n  match p\n    (u, v) → seq.append(v, u)\n",
    ] {
        compare_with_denial(source, &cases, true, Some(json!([[1, 2], [3]])));
        compare_with_denial(source, &cases[..1], true, Some(json!([[1, 2], []])));
        compare_with_denial(source, &cases[..1], true, Some(json!([[1, 2], [3, 4]])));
    }
    // Temporaries end with their arm, short-circuit part or match guard. The
    // slices keep each `map` from joining its `fold`, which would store nothing.
    for source in [
        "main(xs, ys) : Seq I64 × Seq I64 → I64 ←\n  a ← if length(xs) > 1 then fold((t, x) ↦ t + x, 0, slice(0, length(xs), map(x ↦ quotient(6, x), xs))) else 3\n  a + fold((t, y) ↦ t + y, 0, map(y ↦ y + 1, ys))\n",
        "main(xs, ys) : Seq I64 × Seq I64 → I64 ←\n  zs ← map(x ↦ x + 1, xs)\n  if length(ys) > 0 and fold((t, x) ↦ t + x, 0, slice(0, length(ys), map(y ↦ quotient(6, y), ys))) > fold((t, z) ↦ t + z, 0, zs) then toI64(length(zs)) else 0\n",
        "main(xs, ys) : Seq I64 × Seq I64 → I64 ←\n  zs ← map(x ↦ x + 1, xs)\n  k ← match length(ys)\n    1 if fold((t, x) ↦ t + x, 0, slice(0, length(zs), map(z ↦ quotient(6, z), zs))) > 3 → 10\n    1 if fold((t, z) ↦ t + z, 0, zs) > 3 → 20\n    _ → 30\n  k + fold((t, z) ↦ t + z, 0, zs)\n",
    ] {
        compare_with_denial(source, &cases, false, Some(json!([[1, 2], [3]])));
    }
}

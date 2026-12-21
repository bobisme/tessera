//! Structured results through the private word ABI: every published span is an
//! independent owner, and a failure or refused allocation publishes nothing.
use super::{
    sequence::tests::{failure_words, lanes},
    text::tests::run_fixture,
};
use crate::{
    FailureClass,
    modules::{Linked, Project},
    native_ssa::{self, FunctionId, SiteId, storage::StorageVerified},
};
use serde_json::{Value, json};
use std::{fmt::Write, fs, path::Path};

/// One published leaf, in word order.
#[derive(Clone, Copy)]
enum Leaf {
    Int,
    Span,
    OptionSpan,
}
use Leaf::{Int, OptionSpan, Span};

/// Expected words: scalars, and the contents behind each span.
enum Word {
    Scalar(i64),
    Span(Vec<i64>),
}

/// Read leaves in order from the interpreter's rendered result.
fn expected(mut text: &str, layout: &[Leaf]) -> Vec<Word> {
    let mut words = Vec::new();
    for leaf in layout {
        if matches!(leaf, OptionSpan) {
            let none = text.find("None").unwrap_or(usize::MAX);
            let some = text.find("Some(").unwrap_or(usize::MAX);
            assert_ne!(none, some, "{text}");
            words.push(Word::Scalar(i64::from(some < none)));
            text = &text[none.min(some) + 4..];
            if none < some {
                words.push(Word::Span(vec![]));
                continue;
            }
        }
        if matches!(leaf, Int) {
            let digits = |c: char| c == '-' || c.is_ascii_digit();
            text = &text[text.find(digits).unwrap()..];
            let end = text.find(|c| !digits(c)).unwrap();
            words.push(Word::Scalar(text[..end].parse().unwrap()));
            text = &text[end..];
        } else {
            text = &text[text.find('[').unwrap() + 1..];
            let end = text.find(']').unwrap();
            let items = text[..end]
                .split(|c: char| c != '-' && !c.is_ascii_digit())
                .filter(|item| !item.is_empty())
                .map(|item| item.parse().unwrap())
                .collect();
            words.push(Word::Span(items));
            text = &text[end + 1..];
        }
    }
    assert!(!text.contains(['[', '0']), "unread result: {text}");
    words
}

fn link(root: &Path, source: &str) -> Linked {
    let entry = root.join("entry.tes");
    fs::write(&entry, source).unwrap();
    Project::load(&entry).unwrap().link().unwrap()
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

/// Compare each case with the interpreter on both emitters, then refuse each
/// allocation of the last case in turn.
fn compare(source: &str, tables: bool, layout: &[Leaf], cases: &[Value]) {
    let dir = tempfile::tempdir().unwrap();
    let linked = link(dir.path(), source);
    let reference = linked.scalar_plan().unwrap();
    let consume = |checked: StorageVerified<'_>, entry: FunctionId| {
        let module = checked.ssa();
        let mut admitted = native_ssa::sequence::admitted(module);
        admitted.extend(native_ssa::text::admitted(module));
        let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu");
        let mut fixture = String::from("#![allow(dead_code, unused_mut)]\n");
        for name in ["sequence_i64_v1", "utf8_v1", "table_i64_v1"] {
            let path = runtime.join(format!("{name}.rs"));
            writeln!(fixture, "#[path={path:?}] mod {name};").unwrap();
        }
        let words: usize = layout
            .iter()
            .map(|leaf| match leaf {
                Int => 1,
                Span => 2,
                OptionSpan => 3,
            })
            .sum();
        // Every span of the result starts at one of these words.
        let mut at = 0;
        let mut spans = Vec::new();
        for leaf in layout {
            match leaf {
                Int => at += 1,
                Span => {
                    spans.push(at);
                    at += 2;
                }
                OptionSpan => {
                    spans.push(at + 1);
                    at += 3;
                }
            }
        }
        writeln!(
            fixture,
            r#"
use sequence_i64_v1::{{accounting, nc_seq_i64_release_v1}};
unsafe extern "C" {{ fn tessera_fn_{id}(a: *const u64, r: *mut u64, f: *mut u64) -> u32; }}
const WORDS: usize = {words};
const SPANS: &[usize] = &{spans:?};
type Out = [u64; WORDS + 1];
fn invoke(args: &[u64], out: &mut Out, failure: &mut [u64; 4]) -> u32 {{
    unsafe {{ tessera_fn_{id}(args.as_ptr(), out.as_mut_ptr(), failure.as_mut_ptr()) }}
}}
fn items(out: &Out, at: usize) -> &[i64] {{
    if out[at + 1] == 0 {{ assert_eq!(out[at], 0); return &[]; }}
    unsafe {{ std::slice::from_raw_parts(out[at] as *const i64, out[at + 1] as usize) }}
}}
fn release(out: &Out) {{
    for &at in SPANS {{
        unsafe {{ nc_seq_i64_release_v1(out[at..].as_ptr(), std::ptr::null_mut(), std::ptr::null_mut()); }}
    }}
}}
fn main() {{"#,
            id = entry.0,
        )
        .unwrap();
        for input in cases {
            writeln!(fixture, "{{ // {input}").unwrap();
            let inputs = input.as_array().unwrap();
            arguments(&mut fixture, inputs);
            fixture.push_str("let before = accounting::counts(); let mut out: Out = [71; WORDS + 1]; let mut failure = [91,92,93,94];\n");
            let result =
                reference
                    .scalar_plan()
                    .run_ordered(&input.to_string(), false, None, true, false);
            match result {
                Ok((output, warnings)) => {
                    assert!(warnings.is_empty(), "{warnings:?}");
                    fixture.push_str("assert_eq!(invoke(&args, &mut out, &mut failure), 0); assert_eq!(failure, [91,92,93,94]); assert_eq!(out[WORDS], 71);\n");
                    // Published spans outlive and never alias the inputs.
                    for (n, input) in inputs.iter().enumerate() {
                        if input.is_array() {
                            writeln!(fixture, "input{n}.fill(i64::MIN); drop(input{n});").unwrap();
                        }
                    }
                    let mut at = 0;
                    let mut live = 0;
                    for word in expected(&output, layout) {
                        match word {
                            Word::Scalar(value) => {
                                writeln!(fixture, "assert_eq!(out[{at}] as i64, {value}i64);")
                                    .unwrap();
                                at += 1;
                            }
                            Word::Span(items) => {
                                writeln!(
                                    fixture,
                                    "assert_eq!(*items(&out, {at}), {items:?} as [i64; {}]);",
                                    items.len()
                                )
                                .unwrap();
                                live += 8 * items.len();
                                at += 2;
                            }
                        }
                    }
                    assert_eq!(at, words);
                    writeln!(
                        fixture,
                        "assert_eq!(accounting::counts().2, before.2 + {live}); release(&out);"
                    )
                    .unwrap();
                }
                Err(failure) => {
                    let expected = linked.execution_failure(failure);
                    let lanes = lanes(&expected);
                    let site = (0..module.failure_sites.len())
                        .find(|&site| {
                            linked
                                .native_sequence_failure(module, SiteId(site), &lanes)
                                .as_ref()
                                == Some(&expected)
                        })
                        .unwrap_or_else(|| panic!("{expected:?}\n{}", module.dump(None)));
                    writeln!(fixture, "assert_eq!(invoke(&args, &mut out, &mut failure), 1); assert_eq!(out, [71; WORDS + 1]); assert_eq!(failure, {});", failure_words(site, &lanes)).unwrap();
                }
            }
            fixture.push_str("let after = accounting::counts(); assert_eq!(after.0 - before.0, after.1 - before.1); assert_eq!(after.2, before.2);\n}\n");
        }
        let aborts: Vec<_> = module
            .failure_sites
            .iter()
            .enumerate()
            .filter(|(_, site)| site.class == FailureClass::HostAbort)
            .map(|(index, _)| index)
            .collect();
        fixture.push_str("{\n");
        arguments(&mut fixture, cases.last().unwrap().as_array().unwrap());
        writeln!(
            fixture,
            r#"
    let aborts: &[u64] = &{aborts:?};
    let start = accounting::counts();
    let mut out: Out = [71; WORDS + 1]; let mut failure = [91,92,93,94];
    assert_eq!(invoke(&args, &mut out, &mut failure), 0);
    let attempts = accounting::counts().0 - start.0;
    assert!(attempts > 0);
    release(&out);
    for allowed in 0..attempts {{
        let before = accounting::counts();
        accounting::deny_after(allowed);
        let mut out: Out = [71; WORDS + 1]; let mut failure = [91,92,93,94];
        assert_eq!(invoke(&args, &mut out, &mut failure), 1, "denied allocation {{allowed}}");
        assert_eq!(out, [71; WORDS + 1]);
        assert!(aborts.contains(&failure[0]), "{{failure:?}}");
        assert_eq!(failure[1..], [0,0,94]);
        let after = accounting::counts();
        assert_eq!((after.0 - before.0, after.1 - before.1, after.2), (allowed, allowed, before.2));
    }}
}}
}}"#
        )
        .unwrap();
        run_fixture(dir.path(), module, &admitted, fixture);
    };
    if tables {
        linked.with_native_tables(consume)
    } else {
        linked.with_native_sequence(consume)
    }
    .unwrap_or_else(|failure| panic!("{source}\n{failure:?}"));
}

#[test]
fn option_sequences_publish_an_empty_owner_for_none() {
    let cases = [
        json!([[], 0]),
        json!([[1, 2, 3], -1]),
        json!([[1, 2, 3], 3]),
        json!([[1, 2, 3], i64::MIN]),
        json!([[1, 2, 3], 1]),
    ];
    compare(
        "use std.seq as seq\nmain(xs, k) : Seq Int × Int → Option (Seq Int) ← seq.set(k, 9, xs)\n",
        false,
        &[OptionSpan],
        &cases,
    );
    // A borrowed payload is copied, and a shared one is copied once.
    compare(
        "use std.seq as seq\nmain(xs, k) : Seq Int × Int → ⟨a: Option (Seq Int) ∥ b: Option (Seq Int) ∥ c: Option (Seq Int)⟩ ←\n  a ← seq.set(k, 9, xs)\n  ⟨a: a ∥ b: if k > 0 then Some(xs) else None() ∥ c: a⟩\n",
        false,
        &[OptionSpan, OptionSpan, OptionSpan],
        &cases,
    );
}

#[test]
fn interleave_streams_pairs_through_one_flat_concatenation() {
    compare(
        "use std.seq as seq\nmain(xs, ys) : Seq Int × Seq Int → Seq Int ← seq.interleave(map(x ↦ quotient(6, x), xs), ys)\n",
        true,
        &[Span],
        &[
            json!([[], []]),
            json!([[1], []]),
            json!([[], [2, 3]]),
            json!([[1, 2, 3], [4]]),
            json!([[1], [2, 3, 4]]),
            json!([[1, 0], [3, i64::MIN]]),
            json!([[1, 2, 3], [4, 5]]),
        ],
    );
}

#[test]
fn products_transfer_each_owner_once_and_copy_loans() {
    let cases = [
        json!([[]]),
        json!([[1, -2, 3, 0]]),
        json!([[-1]]),
        json!([[4, -5, 6]]),
    ];
    compare(
        "use std.seq as seq\nmain(xs) : Seq Int → (Seq Int, Seq Int) ← seq.partition(x ↦ x > 0, xs)\n",
        false,
        &[Span, Span],
        &cases,
    );
    compare(
        "use std.seq as seq\nmain(xs) : Seq Int → ⟨z: Seq Int ∥ n: Int ∥ y: Seq Int ∥ x: Seq Int ∥ p: (Seq Int, Seq Int)⟩ ←\n  z ← seq.append(xs, xs)\n  ⟨z: z ∥ n: length(z) ∥ y: z ∥ x: xs ∥ p: (xs, map(v ↦ v × 2, z))⟩\n",
        false,
        &[Span, Int, Span, Span, Span, Span],
        &cases,
    );
}

#[test]
fn fields_fail_in_evaluation_order_not_publication_order() {
    let cases = [
        json!([[1, 2], [1]]),
        json!([[1, 0], [i64::MAX]]),
        json!([[1, 2], [i64::MAX]]),
        json!([[1, 0], [1]]),
        json!([[1, 0], []]),
        json!([[1, 2], []]),
        json!([[3, 2], [4, 5]]),
    ];
    // Bindings evaluate the last field first.
    compare(
        "main(xs, ys) : Seq Int × Seq Int → ⟨a: Seq Int ∥ b: Seq Int ∥ n: Int⟩ ←\n  b ← map(y ↦ y + 1, ys)\n  a ← map(x ↦ quotient(6, x), xs)\n  ⟨a: a ∥ b: b ∥ n: quotient(8, length(ys))⟩\n",
        false,
        &[Span, Span, Int],
        &cases,
    );
    // Inline fields evaluate in source order.
    compare(
        "use std.seq as seq\nmain(xs, ys) : Seq Int × Seq Int → ⟨a: Seq Int ∥ n: Int ∥ b: Seq Int ∥ s: Option (Seq Int)⟩ ← ⟨a: map(x ↦ quotient(6, x), xs) ∥ n: quotient(8, length(ys)) ∥ b: slice(1, 2, map(y ↦ y + 1, ys)) ∥ s: seq.set(0, xs[1], ys)⟩\n",
        false,
        &[Span, Int, Span, OptionSpan],
        &cases,
    );
}

#[test]
fn tables_share_the_structured_publication() {
    compare(
        "main(xs, k) : Seq Int × Int → ⟨m: Map Int Int ∥ s: Set Int ∥ e: Seq (Int, Int) ∥ o: Option (Map Int Int) ∥ n: Int⟩ ←\n  m ← frequencies(xs)\n  more ← mapInsert(k, 7, m)\n  ⟨m: m ∥ s: setFromItems(xs) ∥ e: mapEntries(more) ∥ o: if k > 0 then Some(more) else None() ∥ n: mapGet(2, m)⟩\n",
        true,
        &[Span, Span, Span, OptionSpan, Int],
        &[
            json!([[], 1]),
            json!([[2, 5, 2], 0]),
            json!([[1], 0]),
            json!([[2, 5, 2, 1], 5]),
        ],
    );
}

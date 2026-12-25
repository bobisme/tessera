//! Types without values in packaged native programs: an empty map whose type is
//! never decided (bn-2h0qp), and `IOError` in a program without effects
//! (bn-34ygo).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, Program, each};
use std::path::Path;

fn check(cases: &[(&str, &str, &[&str])]) {
    let packaged = Packaged::new();
    each(cases, |&(name, source, inputs)| {
        let inputs: Vec<_> = inputs.iter().map(|&input| ("", input)).collect();
        let program = Program {
            // Stock Rust cannot show an `IOError`.
            stock: !["inside", "bare"].contains(&name),
            ..packaged.program(name, source)
        };
        packaged.compare(&program, &inputs);
    });
}

#[test]
fn empty_collections_without_a_decided_type() {
    check(&[
        (
            // Nothing says what the keys are, or the values.
            "undecided",
            "main(n) : Int → (Int, Int, Int, Bool, String, Seq (String, Int)) ←
  absent ← length(getOr(None(), mapFromEntries([])))
  entries ← fold((s, e) ↦ s + 1, n, mapEntries(mapFromEntries([])))
  values ← length(mapFromEntries(map(x ↦ (\"a\", x), []))) + length(setItems(setFromItems([])))
  same ← mapFromEntries([]) = mapFromEntries([(\"a\", n)])
  shown ← f\"{(n, mapFromEntries([]), Some(setFromItems([])))}\"
  (absent, entries, values, same, shown, mapEntries(mapFromEntries([])))
",
            &["[3]"],
        ),
        (
            // The other side decides, so the empty one is widened.
            "widened",
            "main(n) : Int → (Map String Int, Set String, Map String (Map Int F64), Seq (Map Rune Int)) ←
  counts ← if n > 2 then Some(mapFromEntries([(\"a\", n)])) else None()
  names ← if n > 2 then Some(setFromItems([\"b\"])) else None()
  nested ← if n > 2 then Some(mapFromEntries([(\"c\", mapFromEntries([(n, 1.5)]))])) else None()
  each ← map(r ↦ getOr(if r = 'x' then Some(mapFromEntries([(r, n)])) else None(), mapFromEntries([])), ['x', 'y'])
  counted ← mapInsert(\"z\", n, getOr(counts, mapFromEntries([])))
  (counted, setInsert(\"z\", getOr(names, setFromItems([]))), getOr(nested, mapFromEntries([])), each)
",
            &["[1]", "[4]"],
        ),
        (
            // The items of these lists have no values either.
            "literals",
            "main(n) : Int → (Seq Int, Seq String, Seq (Int, F64)) ←
  ints ← match None()
    Some(y) → [y, y]
    None → [n]
  texts ← match Err(n)
    Ok(y) → [y]
    Err(k) → [f\"{k}\"]
  pairs ← match None()
    Some(y) → [(n, 0.5), y]
    None → [(n, 1.5)]
  (ints, texts, pairs)
",
            &["[1]"],
        ),
    ]);
}

#[test]
fn an_io_error_in_a_program_without_effects() {
    let error = "type E ← Bad(Int) | Io(IOError) | Closed
f(n) : Int → Result Int E ← if n > 1 then Ok(n) else Err(Bad(n))
";
    let result = format!("{error}main(n) : Int → Result Int E ← Ok(f(n)? + f(n + 1)?)\n");
    let inside = format!(
        "{error}show(e) : E → String ← match e
  Bad(n) → f\"bad {{n}}\"
  Io(e) → f\"io {{e}}\"
  Closed → \"closed\"
main(n) : Int → (String, Bool, String, Seq (Result Int E), Map Int E) ←
  shown ← match f(n)
    Ok(x) → f\"{{x}}\"
    Err(e) → show(e)
  (shown, f(n) = Err(Bad(n)), f\"{{f(n)}}\", map(f, [0, n]), mapFromEntries([(n, Closed()), (3, Bad(n))]))
"
    );
    let bare = "f(n) : Int → Result Int IOError ← Ok(n + 1)
main(n) : Int → (Int, Option IOError, Seq IOError, Seq (Int, Option IOError), Map String IOError) ←
  (getOr(f(n), 3), None(), [], [(n, None())], mapFromEntries([]))
";
    let set = "type E ← Io(IOError) | Bad
type G ← Worse(Int)
a(n) : Int → Result Int E ← if n > 1 then Ok(n) else Err(Bad())
b(n) : Int → Result Int G ← if n < 9 then Ok(n) else Err(Worse(n))
main(n) : Int → Result Int (ErrorSet (G, E)) ← Ok(a(n)? + b(n)?)
";
    check(&[
        ("result", &result, &["[0]", "[1]", "[5]"]),
        ("inside", &inside, &["[0]", "[5]"]),
        ("bare", bare, &["[0]"]),
        ("set", set, &["[0]", "[5]", "[9]"]),
    ]);
}

/// Pure helpers share the error type of a program that reads files.
#[test]
fn a_pure_helper_of_a_program_with_effects() {
    let packaged = Packaged::new();
    let cases = [
        (
            "examples/std-word-count-cli.tes",
            "count",
            &[r#"["The cat the dog"]"#, r#"[""]"#][..],
        ),
        (
            "examples/shakespeare.tes",
            "encodePrompt",
            &[r#"["abc","cab"]"#, r#"["abc",""]"#, r#"["abc","abd"]"#],
        ),
        ("examples/csv-totals.tes", "start", &["[]"]),
    ];
    each(&cases, |&(source, entry, inputs)| {
        let program = Program {
            source: Path::new(env!("CARGO_MANIFEST_DIR")).join(source),
            only: Some(entry),
            ..packaged.program(entry, "")
        };
        let inputs: Vec<_> = inputs.iter().map(|&input| ("", input)).collect();
        packaged.compare(&program, &inputs);
    });
}

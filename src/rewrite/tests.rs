//! The old forms here are what the rules are about: rewrite:keep:file
use super::{places, rewrite};

fn new(text: &str) -> String {
    let new = rewrite(text).unwrap_or_else(|left| panic!("{text}: {left:?}"));
    let again = rewrite(&new.text).unwrap();
    assert!(
        again.sites.is_empty() && again.text == new.text,
        "{}",
        new.text
    );
    new.text
}

#[test]
fn signatures_put_types_beside_parameters() {
    for (old, expected) in [
        ("f(x) : Int → Int ← x\n", "f(x: Int) → Int ← x\n"),
        (
            "pub f(g,(a, b)) : (Int → Int) × (Int, Int) → Seq Int ← [g(a)]  # why\n",
            "pub f(g: (Int → Int),(a, b): (Int, Int)) → Seq Int ← [g(a)]  # why\n",
        ),
        (
            "f(a, b)\n  : Matrix Int m n × Vec Int n\n  → Int\n  effects\n    io.stdout\n  ← 1\n",
            "f(a: Matrix Int m n, b: Vec Int n)\n  → Int\n  effects\n    io.stdout\n  ← 1\n",
        ),
        (
            "f(a, b) : (Int, Seq Int) → Int ← a\n",
            "f(a: Int, b: Seq Int) → Int ← a\n",
        ),
        ("main() : () → Int ← 1\n", "main() → Int ← 1\n"),
        // The module parser of today wants the arrow on the first line.
        (
            "main()\n  : () → Int\n  effects\n    task.schedule\n  ← 1\n",
            "main() → Int\n  effects\n    task.schedule\n  ← 1\n",
        ),
        (
            "f(x) : ⟨a: Int ∥ b: Int[0..9]⟩ → (Int → Int) ← x\n",
            "f(x: ⟨a: Int ∥ b: Int[0..9]⟩) → (Int → Int) ← x\n",
        ),
        ("f(x: Int) → Int ← x\n", "f(x: Int) → Int ← x\n"),
    ] {
        assert_eq!(new(old), expected);
    }
}

#[test]
fn a_signature_that_does_not_fit_stays_and_is_named() {
    for (old, why) in [
        ("f(x) : Int ← 1\n", "no function type"),
        ("f(p) : Int × Int → Int ← 1\n", "1 parameters"),
        ("f(x, y) : Int → Int ← 1\n", "2 parameters"),
        ("f(x)\n  # the length\n  : Int → Int\n  ← 1\n", "comment"),
        ("f(x: Int) : Int → Int ← 1\n", "types beside"),
    ] {
        let new = rewrite(old).unwrap();
        assert_eq!(new.text, old);
        assert!(
            new.left.len() == 1 && new.left[0].why.contains(why),
            "{:?}",
            new.left
        );
    }
}

#[test]
fn applications_get_brackets() {
    for (old, expected) in [
        (
            "f(x) ← sum x + length (x)²\n",
            "f(x) ← sum(x) + length(x)²\n",
        ),
        (
            "f(x) ← f\"{sum x}\" # sum x\n",
            "f(x) ← f\"{sum(x)}\" # sum x\n",
        ),
        ("f(x) ← sum sort(x)[0]\n", "f(x) ← sum(sort(x)[0])\n"),
        (
            "f(x) ← x → take 3 → head 1\n",
            "f(x) ← x → take(3) → head(1)\n",
        ),
        (
            "f(x) ← x → reshape [2,3] → sumAxis 0\n",
            "f(x) ← x → reshape([2,3]) → sumAxis(0)\n",
        ),
        (
            "f(x) ← (x → swapAxes 0 1) → sliceAxis 1 0 2\n",
            "f(x) ← (x → swapAxes(0, 1)) → sliceAxis(1, 0, 2)\n",
        ),
        ("f(x) ← not x and not (x)\n", "f(x) ← not x and not (x)\n"),
        (
            "test f\n  \"a\": sum xs ⇒ length ys\n\nproperty \"p\"\n  for x: Int\n    assert abs x ≥ 0\n",
            "test f\n  \"a\": sum(xs) ⇒ length(ys)\n\nproperty \"p\"\n  for x: Int\n    assert abs(x) ≥ 0\n",
        ),
        (
            "f(x: Int) → Int\n  spec\n    requires length x > 0\n    ensures result smallest-of input\n  ← x\n",
            "f(x: Int) → Int\n  spec\n    requires length x > 0\n    ensures result smallest-of input\n  ← x\n",
        ),
    ] {
        assert_eq!(new(old), expected);
    }
}

#[test]
fn a_function_of_ones_own_keeps_its_argument_in_a_pipeline() {
    let imports = "use std.seq as seq\nuse self.other (far, near as close)\nuse self.help\n";
    for (stage, expected) in [
        ("own(1)", "own(1, _)"),
        ("own()", "own(_)"),
        ("far(1)", "far(1, _)"),
        ("close(1)", "close(1, _)"),
        ("help.go(1)", "help.go(1, _)"),
        ("bound(1)", "bound(1, _)"),
        ("given(1)", "given(1, _)"),
        ("own(_, 1)", "own(_, 1)"),
        ("map(own)", "map(own)"),
        ("seq.take(1)", "seq.take(1)"),
        ("own", "own"),
    ] {
        let text = |stage| {
            format!("{imports}own(a, b) ← a\nf(x, given) ←\n  bound ← (a, b) ↦ a\n  x → {stage}\n")
        };
        let text = |stage| text(stage).replace(" as seq", "");
        assert_eq!(new(&text(stage)), text(expected));
    }
    // A function of the library keeps its order, also with the name of another.
    for (import, expected) in [
        ("std.array (length as sum)", "sum(1)"),
        ("self.other (sum)", "sum(1, _)"),
    ] {
        let text = |stage| format!("use {import}\nf(x) ← x → {stage}\n");
        assert_eq!(new(&text("sum(1)")), text(expected));
    }
    let all = "use self.other (*)\nf(x) ← x → far(1) → map(far)\n";
    let left = rewrite(all).unwrap();
    assert!(left.text == all && left.left.len() == 1, "{left:?}");
}

#[test]
fn imports_drop_a_name_that_says_the_same() {
    let old = "use std.seq as seq\npub use self.a.b as b\nuse std.text as t\nuse std (json as json)\nf ← 1\n";
    let expected =
        "use std.seq\npub use self.a.b\nuse std.text as t\nuse std (json as json)\nf ← 1\n";
    assert_eq!(new(old), expected);
}

#[test]
fn pages_and_comments_have_programs_in_blocks() {
    let page = "Text `f(x) : Int → Int`.\n\n```tessera\nf(x) : Int → Int ←\n\n  sum x\n```\n\n- item\n\n  ```\n  g(x) : Int → Int ← x\n  ```\n\n```text\nf(x) : Int → 3\n```\n";
    let new = places::page(page, "");
    assert_eq!(
        new.text,
        "Text `f(x) : Int → Int`.\n\n```tessera\nf(x: Int) → Int ←\n\n  sum(x)\n```\n\n- item\n\n  ```\n  g(x: Int) → Int ← x\n  ```\n\n```text\nf(x) : Int → 3\n```\n"
    );
    let program = "## Adds.\n##\n## ```tes\n## g(x) : Int → Int ← x\n##\n## h(x) ← sum x\n## ```\nf(x) : Int → Int ← x\n";
    assert_eq!(
        places::program(program).unwrap().text,
        "## Adds.\n##\n## ```tes\n## g(x: Int) → Int ← x\n##\n## h(x) ← sum(x)\n## ```\nf(x: Int) → Int ← x\n"
    );
}

#[test]
fn rust_strings_keep_their_escapes_and_lines() {
    for (old, expected) in [
        (
            r#"run("main(s, n) : String × Int → Int ←\n  t ← \"a\\n\u{e9}\"\n  length s\n", 'x')"#,
            r#"run("main(s: String, n: Int) → Int ←\n  t ← \"a\\n\u{e9}\"\n  length(s)\n", 'x')"#,
        ),
        (
            "let a = \"main(x) : Int → Int ←\\n\\\n         \\x20 abs x\\n\";",
            "let a = \"main(x: Int) → Int ←\\n\\\n         \\x20 abs(x)\\n\";",
        ),
        (
            "r#\"\nf(x) : Int → String ← \"a\"\n\"#",
            "r#\"\nf(x: Int) → String ← \"a\"\n\"#",
        ),
        // No programs: a comment, a message, a result, a piece and a byte string.
        (
            "// \"f(x) ← sum x\"\n(\"write sum xs\", \"⟨a: 1⟩\", \"x → sum y\", b\"f(x) <- x\", 'a, '\"')",
            "// \"f(x) ← sum x\"\n(\"write sum xs\", \"⟨a: 1⟩\", \"x → sum y\", b\"f(x) <- x\", 'a, '\"')",
        ),
        (
            "// rewrite:keep, the old form\n\"f(x) ← sum x\", \"g(x) ← sum x\"\n\"h(x) ← sum x\"",
            "// rewrite:keep, the old form\n\"f(x) ← sum x\", \"g(x) ← sum x\"\n\"h(x) ← sum(x)\"",
        ),
    ] {
        let new = places::rust(old);
        assert_eq!(new.text, expected);
        assert_eq!(places::rust(&new.text).text, expected);
    }
    let text = "    /// Old forms: rewrite:keep\n    #[test]\n    fn old() {\n        (\"f(x) ← sum x\",\n            \"g(x) ← sum x\");\n    }\n\n    fn new() { \"f(x) ← sum x\" }\n";
    let expected = text.replace("{ \"f(x) ← sum x\" }", "{ \"f(x) ← sum(x)\" }");
    assert_eq!(places::rust(text).text, expected);
    let file = "//! rewrite:keep:file\nconst A: &str = \"f(x) ← sum x\";\n";
    assert_eq!(places::rust(file).text, file);
}

#[test]
fn line_breaks_in_a_string_stay_what_they_are() {
    let old = "f(x)\n  : Int\n  × Int → Int\n  ← x\n";
    let old = old.replace("f(x)", "f(x, y)");
    let new = "f(x: Int, y: Int)\n  → Int\n  ← x\n";
    let broken = |text: &str| format!("let a = \"{text}\";\n");
    assert_eq!(places::rust(&broken(&old)).text, broken(new));
    let escaped = |text: &str| broken(&text.replace('\n', "\\n"));
    assert_eq!(places::rust(&escaped(&old)).text, escaped(new));
}

#[test]
fn skipped_strings_and_lost_patterns_are_named() {
    let old = "const A: &str = \"f(xs) : Seq Int → Int ← sum xs\";\n// rewrite:keep\nlet b = \"g(x) ← sum x\";\n\n\nlet c = [\"x → sum y\", \"plain\"];\nA.replace(\"sum xs\", \"1\").replace(\"Seq Int\", \"Seq F64\").replace(\"gone\", \"1\");\n";
    let new = places::rust(old);
    let skipped: Vec<_> = new
        .skipped
        .iter()
        .map(|left| (left.line, &*left.why))
        .collect();
    assert_eq!(
        skipped,
        [
            (3, "a mark keeps it: g(x) ← sum x"),
            (6, "no program: x → sum y")
        ]
    );
    let lost = |others: &[(&str, &str)]| {
        let lost = places::lost_patterns(old, &new.text, others);
        lost.into_iter()
            .map(|left| (left.line, left.why))
            .collect::<Vec<_>>()
    };
    let why = |pattern| format!("fewer texts have this pattern now: {pattern}");
    assert_eq!(lost(&[]), [(7, why("sum xs"))]);
    assert_eq!(
        lost(&[("gone", "went")]),
        [(7, why("sum xs")), (7, why("gone"))]
    );
}

/// What fills a hole can be half of a call, or several lines (bn-3lzjl: a trial made
/// `{source}(_) → 0` of the first one here).
#[test]
fn a_hole_is_no_function_and_no_argument() {
    for (old, expected) in [
        (
            "format!(\"f(x) : {ty} → Int ←\\n  match x\\n{source}    _ → 0\\n\")",
            "format!(\"f(x) : {ty} → Int ←\\n  match x\\n{source}    _ → 0\\n\")",
        ),
        (
            "format!(\"f(x) : Seq {ty} → Int ←\\n  a ← sum x\\n  g(x){tail}\\n\")",
            "format!(\"f(x: Seq {ty}) → Int ←\\n  a ← sum(x)\\n  g(x){tail}\\n\")",
        ),
        (
            "format!(\"f(x) ← ⟨a: f\\\"{{sum x}}\\\" ∥ b: sum {x}⟩\")",
            "format!(\"f(x) ← ⟨a: f\\\"{{sum(x)}}\\\" ∥ b: sum {x}⟩\")",
        ),
        // An assertion fills in its message and not what it compares.
        (
            "assert_eq!(old(\"f(x) ← ⟨a: f\\\"{sum x}\\\"⟩\"), \"f(x) ← sum x\", \"g(x) ← sum x + {}\", 1)",
            "assert_eq!(old(\"f(x) ← ⟨a: f\\\"{sum(x)}\\\"⟩\"), \"f(x) ← sum(x)\", \"g(x) ← sum(x) + {}\", 1)",
        ),
        (
            "write!(\n    out,\n    \"f(x) : Int → Int ← {body}\"\n)",
            "write!(\n    out,\n    \"f(x: Int) → Int ← {body}\"\n)",
        ),
    ] {
        let new = places::rust(old);
        assert_eq!(new.text, expected);
        assert_eq!(places::rust(&new.text).text, expected);
    }
}

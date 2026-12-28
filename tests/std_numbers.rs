//! Rounding, remainders, fixed decimals and character codes in std, and the
//! places where naming an index or starting a line with a list went wrong.
#[path = "support/builds.rs"]
mod builds;

use std::{fs, path::Path, process::Command};

fn cli(command: &str, entry: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg(command)
        .arg(entry)
        .args(args)
        .output()
        .unwrap();
    let text = [output.stdout, output.stderr].concat();
    (
        output.status.success(),
        String::from_utf8(text).unwrap().trim().into(),
    )
}

/// What a program prints in the interpreter, and in every build.
fn results(source: &str, input: &str) -> [String; 2] {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    let file = dir.path().join("input");
    fs::write(&entry, source).unwrap();
    fs::write(&file, input).unwrap();
    let (ran, found) = cli("run", &entry, &[file.to_str().unwrap()]);
    assert!(ran, "{source}: {found}");
    let mut printed = String::new();
    for backend in builds::backends() {
        let program = dir.path().join(backend);
        let (built, message) = cli(
            "build",
            &entry,
            &["--backend", backend, "-o", program.to_str().unwrap()],
        );
        assert!(built, "{source}: {message}");
        let output = Command::new(&program)
            .stdin(fs::File::open(&file).unwrap())
            .output()
            .unwrap();
        let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
        if printed.is_empty() {
            printed = text.trim().into();
        }
        assert_eq!(text.trim(), printed, "{backend}: {source}");
    }
    [found, printed]
}

fn assert_result(source: &str, input: &str, expected: &str) {
    let expected = format!("⟨result: {expected}⟩");
    assert_eq!(results(source, input), [&*expected, &*expected], "{source}");
}

#[test]
fn reals_round_to_whole_numbers() {
    let source = "use std.math (floor, ceiling, truncate, round)\n\
                  all(x: F64) → Seq Int ← [floor(x), ceiling(x), truncate(x), round(x)]\n\
                  main(xs: Seq F64) → Seq (Seq Int) ← map(all, xs)\n";
    assert_result(
        source,
        "[[2.5, 3.5, -2.5, -0.5, 0.49999999999999994, 4503599627370495.5, -9223372036854775808.0]]",
        "[[2, 3, 2, 2], [3, 4, 3, 4], [-3, -2, -2, -2], [-1, 0, 0, 0], [0, 1, 0, 0], \
         [4503599627370495, 4503599627370496, 4503599627370495, 4503599627370496], \
         [-9223372036854775808, -9223372036854775808, -9223372036854775808, -9223372036854775808]]",
    );
}

#[test]
fn remainders_follow_either_sign() {
    let source = "use std.math (remainder, modulo)\n\
                  both(x: (Int, Int)) → (Int, Int) ← (remainder(x.0, x.1), modulo(x.0, x.1))\n\
                  main(xs: Seq (Int, Int)) → Seq (Int, Int) ← map(both, xs)\n";
    assert_result(
        source,
        "[[[7, 3], [-7, 3], [7, -3], [-7, -3], [6, 3], [-9223372036854775808, -1]]]",
        "[(1, 1), (-1, 2), (1, -2), (-1, -1), (0, 0), (0, 0)]",
    );
}

/// Expected values come from Python's `format`, which rounds the exact value.
#[test]
fn fixed_decimals_round_the_exact_value() {
    for (places, expected) in [
        (0, r#"["0", "2", "2", "3", "1", "-0", "100"]"#),
        (
            2,
            r#"["0.12", "1.50", "2.50", "2.67", "1.00", "-0.00", "100.00"]"#,
        ),
        (
            3,
            r#"["0.125", "1.500", "2.500", "2.675", "1.005", "-0.001", "99.995"]"#,
        ),
    ] {
        assert_result(
            &format!(
                "use std.text\nmain(xs: Seq F64) → Seq String ← map(x ↦ text.formatFixed(x, {places}), xs)\n"
            ),
            "[[0.125, 1.5, 2.5, 2.675, 1.005, -0.001, 99.995]]",
            expected,
        );
    }
}

#[test]
fn runes_convert_to_and_from_their_numbers() {
    let source = "use std.text (codePoint, fromCodePoint)\n\
                  back(code: Int) → Option Int ←\n  match fromCodePoint(code)\n    None → None()\n    Some(rune) → Some(codePoint(rune))\n\
                  main(xs: Seq Int) → Seq (Option Int) ← map(back, xs)\n";
    assert_result(
        source,
        "[[97, 233, 2048, 55295, 55296, 57343, 57344, 1114111, 1114112, -1]]",
        "[Some(97), Some(233), Some(2048), Some(55295), None, None, Some(57344), Some(1114111), None, None]",
    );
}

#[test]
fn text_is_padded_by_scalars() {
    assert_result(
        "use std.text (padStart)\nmain(xs: Seq String) → Seq String ← map(x ↦ padStart(x, 3, '·'), xs)\n",
        r#"[["", "é", "abc", "long"]]"#,
        r#"["···", "··é", "abc", "long"]"#,
    );
}

#[test]
fn an_index_can_call_a_helper() {
    assert_result(
        "low(a: Int) → Int ← a - 1\nat(s: Seq Int, a: Int) → Int ← s[low(a)] + s[low(a)]\nmain(u: Int) → Int ← at([5, 6, 7], u)\n",
        "3",
        "14",
    );
}

#[test]
fn a_list_on_its_own_line_is_a_value() {
    assert_result(
        "f(a: Int, b: Seq Int) → Seq Int ←\n  y ← b\n  [a, length(y)]\nmain(u: Int) → Seq Int ← f(u, [7, 8])\n",
        "3",
        "[3, 2]",
    );
}

#[test]
fn renaming_a_binding_reaches_its_use_as_an_index() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(
        &entry,
        "at(s: Seq Int, a: Int) → Int ←\n  b ← a - 1\n  s[b] + b\nmain(u: Int) → Int ← at([5, 6, 7], u)\n",
    )
    .unwrap();
    let (renamed, message) = cli("rename", &entry, &["2:3", "place"]);
    assert!(renamed, "{message}");
    let text = fs::read_to_string(&entry).unwrap();
    assert!(text.contains("s[place] + place"), "{text}");
}

#[test]
fn an_unknown_name_points_to_the_module_that_has_it() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    for (name, import) in [
        ("floor", "use std.math (floor)"),
        ("sqrtt", ""),
        ("formatFixed", "use std.text (formatFixed)"),
        ("append", "use std.seq (append)"),
    ] {
        fs::write(&entry, format!("main(u: Int) → Int ← {name}(u)\n")).unwrap();
        let (accepted, text) = cli("check", &entry, &["--no-lean"]);
        assert!(
            !accepted && text.contains(&format!("unknown name '{name}'")),
            "{text}"
        );
        assert_eq!(
            text.contains("import it with"),
            !import.is_empty(),
            "{text}"
        );
        assert!(text.contains(import), "{text}");
    }
}

#[test]
fn a_minus_can_start_the_line_after_a_binding() {
    for (body, expected) in [
        ("y ← b\n  -a", "-3"),
        ("y ← b\n  -(a + y)", "-4"),
        ("y ← b\n  -1", "-1"),
        ("y ← b\n  z ← -y\n  −z", "1"),
        // Deeper lines and open brackets still continue the binding.
        ("y ← b\n    - a\n  y", "-2"),
        ("y ← (b\n  - a)\n  y", "-2"),
        ("b\n    - a", "-2"),
        ("y ← match a\n    3 → b\n    _ → 0\n  -y", "-1"),
    ] {
        let source = format!("f(a: Int, b: Int) → Int ←\n  {body}\nmain(u: Int) → Int ← f(u, 1)\n");
        assert_result(&source, "3", expected);
    }
}

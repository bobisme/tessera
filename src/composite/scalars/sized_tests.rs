//! I64 beside Int in the type check, and the same code for both below it.
use crate::modules::Project;
use crate::source;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

#[path = "sized_primitives_tests.rs"]
mod primitives;

/// The program with I64 for each Int without bounds, and `toI64` for `toInt`.
/// The names have the same lengths, so every position stays the same.
fn twin(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for token in source::scan(text).tokens {
        let word = &text[token.span.clone()];
        let bounded = text[token.span.end..].starts_with('[');
        let new = match word {
            "Int" if !bounded => "I64",
            "toInt" if !bounded => "toI64",
            _ => continue,
        };
        out.push_str(&text[from..token.span.start]);
        out.push_str(new);
        from = token.span.end;
    }
    out + &text[from..]
}

/// Whether a program without inputs passes the type check.
fn program(source: &str) -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    fs::write(&path, format!("{source}\n")).unwrap();
    let linked = Project::load(&path)?.link()?;
    if linked.has_host_calls() {
        return linked.scalar_plan().map(|_| ());
    }
    linked
        .composite_program_with_failure()
        .map(|_| ())
        .map_err(|e| e.message)
}

/// The native code of a program, or None if there is no native form of it.
fn ssa(entry: &Path, root: &Path) -> Option<String> {
    let linked = Project::load(entry).ok()?.link().ok()?;
    linked
        .with_native_launcher(true, false, |module, _, _| module.dump(Some(root)))
        .ok()
        // The one name that a failure can report.
        .map(|dump| dump.replace("\"toI64\"", "\"toInt\""))
}

/// Every string literal of a Rust test that may be a program.
fn embedded(text: &str) -> Vec<String> {
    let mut found = vec![];
    let mut rest = text;
    while let Some(at) = rest.find(['"', '\'', '/']) {
        let raw = rest[..at].trim_end_matches('#');
        let hashes = at - raw.len();
        let is_raw = raw.ends_with('r');
        let after = &rest[at + 1..];
        match rest.as_bytes()[at] {
            b'/' if after.starts_with('/') => {
                rest = after.split_once('\n').map_or("", |(_, rest)| rest);
            }
            b'/' => rest = after,
            // A character literal can hold a quote.
            b'\'' => {
                let mut chars = after.char_indices();
                rest = match (chars.next(), chars.next()) {
                    (Some((_, '\\')), _) => {
                        after[1..].split_once('\'').map_or("", |(_, rest)| rest)
                    }
                    (Some(_), Some((end, '\''))) => &after[end + 1..],
                    _ => after,
                };
            }
            _ if is_raw => {
                let end = format!("\"{}", "#".repeat(hashes));
                let Some((body, tail)) = after.split_once(&end) else {
                    break;
                };
                found.push(body.to_owned());
                rest = tail;
            }
            _ => {
                let mut body = String::new();
                let mut chars = after.char_indices().peekable();
                let mut end = after.len();
                while let Some((at, c)) = chars.next() {
                    match c {
                        '"' => {
                            end = at + 1;
                            break;
                        }
                        '\\' => match chars.next() {
                            Some((_, 'n')) => body.push('\n'),
                            Some((_, 't')) => body.push('\t'),
                            Some((_, '\n')) => {
                                while chars.next_if(|(_, c)| c.is_whitespace()).is_some() {}
                            }
                            Some((_, c)) => body.push(c),
                            None => {}
                        },
                        c => body.push(c),
                    }
                }
                found.push(body);
                rest = &after[end..];
            }
        }
    }
    found.retain(|text| text.contains('←') && text.contains("Int"));
    found
}

fn files(directory: &Path, extension: &str, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path, extension, found);
        } else if path.extension().is_some_and(|e| e == extension) {
            found.push(path);
        }
    }
    found.sort();
}

#[derive(Default)]
struct Count {
    native: usize,
    refused: usize,
    same: usize,
}

/// Compare the native code of a program with that of its twin.
fn compare(name: &str, text: &str, count: &mut Count) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("main.tes");
    fs::write(&path, text).unwrap();
    let Some(plain) = ssa(&path, &root) else {
        return;
    };
    let other = twin(text);
    if other == text {
        return;
    }
    count.native += 1;
    fs::write(&path, &other).unwrap();
    let Some(sized) = ssa(&path, &root) else {
        count.refused += 1;
        return;
    };
    assert_eq!(plain, sized, "{name} gives other code with I64:\n{other}");
    count.same += 1;
}

fn compare_embedded(directory: &str, part: usize, parts: usize) -> Count {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut sources = vec![];
    files(&root.join(directory), "rs", &mut sources);
    let mut programs = BTreeSet::new();
    for path in sources {
        let name = path
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        if !name.contains("native") {
            continue;
        }
        for text in embedded(&fs::read_to_string(&path).unwrap()) {
            programs.insert((text, name.clone()));
        }
    }
    let mut count = Count::default();
    for (text, name) in programs.iter().skip(part).step_by(parts) {
        compare(name, text, &mut count);
    }
    println!(
        "{directory} {part}/{parts}: {} programs, {} the same, {} refused",
        count.native, count.same, count.refused
    );
    count
}

fn compare_files(directory: &str) -> Count {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = vec![];
    files(&root.join(directory), "tes", &mut found);
    let mut count = Count::default();
    for path in found {
        compare(
            &path.to_string_lossy(),
            &fs::read_to_string(&path).unwrap(),
            &mut count,
        );
    }
    println!(
        "{directory}: {} programs, {} the same, {} refused",
        count.native, count.same, count.refused
    );
    count
}

/// Programs in the Rust sources of the native suite, by directory. Each part is
/// one test, so that none takes long.
macro_rules! embedded_programs {
    ($($name:ident: $directory:literal, $part:literal / $parts:literal, $least:literal;)*) => {
        $(#[test]
        fn $name() {
            let count = compare_embedded($directory, $part, $parts);
            assert!(count.same >= $least, "only {} programs compared", count.same);
        })*
    };
}

embedded_programs! {
    native_programs_of_src_0: "src", 0 / 4, 30;
    native_programs_of_src_1: "src", 1 / 4, 30;
    native_programs_of_src_2: "src", 2 / 4, 30;
    native_programs_of_src_3: "src", 3 / 4, 30;
    native_programs_of_tests_0: "tests", 0 / 4, 65;
    native_programs_of_tests_1: "tests", 1 / 4, 65;
    native_programs_of_tests_2: "tests", 2 / 4, 65;
    native_programs_of_tests_3: "tests", 3 / 4, 65;
}

#[test]
fn example_programs_have_the_same_native_code() {
    assert!(compare_files("examples").same >= 25);
}

#[test]
fn fixture_programs_have_the_same_native_code() {
    assert!(compare_files("tests/fixtures").same >= 55);
}

fn checks(source: &str) {
    if let Err(error) = program(source) {
        panic!("{source}\n{error}");
    }
}

fn refuses(source: &str, message: &str) {
    match program(source) {
        Ok(()) => panic!("accepted:\n{source}"),
        Err(error) => assert!(error.contains(message), "{source}\n{error}"),
    }
}

#[test]
fn an_int_with_known_bounds_takes_the_type_i64() {
    for source in [
        "main(x: I64) → I64 ← 1 + x × 2 - 3",
        "main(x: I64) → I64 ←\n  one ← 1\n  x + one",
        "main(x: I64, xs: Seq Bool) → I64 ← x + length(xs) - 1",
        "main(x: I64, n: Int[0..9]) → I64 ← x + n × 2",
        "main(n: Int[0..9]) → I64 ← n",
        "main(x: I64) → Bool ← 0 ≤ x < 10 or x = 12",
        "main(x: I64) → I64 ← if x > 1 then x else 0",
        "main(x: I64) → I64 ← match x\n  4 → 40\n  _ → x",
        "main(x: I64) → Seq I64 ← [x, 1, length([x])]",
        "main(x: I64) → (I64, Option I64) ← (1, if x > 1 then Some(2) else None())",
        "main(x: I64) → ⟨a: I64 ∥ b: Int⟩ ← ⟨a: 1 ∥ b: 2⟩",
        "main(x: I64) → Map I64 I64 ← mapInsert(5, 6, mapFromEntries([(x, 1), (2, x)]))",
        "add(a: I64, b: I64) → I64 ← a + b\nmain(x: I64) → I64 ← add(x, 1)",
        "type T ← Leaf(I64) | Pair(I64, Int)\nmain(x: I64) → T ← if x > 2 then Leaf(9) else Pair(x, 2)",
        "main(x: I64) → I64 ← [[1, 2], [3, 4]][1][0]",
        "main(x: I64) → Seq I64 ← 0..<x",
        "main(x: I64) → Seq I64 ← x..=9",
        "main(xs: Seq I64, x: I64) → I64 ← xs[x]",
        "main(x: I64) → F64 ← x ÷ 2 + x × 1.5",
        "main(x: I64) → I64 ← -9223372036854775808",
    ] {
        checks(source);
    }
}

#[test]
fn a_loop_that_starts_from_a_literal_works_on_i64() {
    for source in [
        "main(xs: Seq I64) → I64 ← fold((a, y) ↦ a + y, 0, xs)",
        "main(xs: Seq I64) → I64 ← fold((a, y) ↦ if y > 1 then a + y else a, 0, xs)",
        "main(xs: Seq I64) → ⟨total: I64 ∥ n: Int⟩ ← fold((a, y) ↦ ⟨total: a.total + y ∥ n: a.n + 1⟩, ⟨total: 0 ∥ n: 0⟩, xs)",
        "main(xs: Seq I64) → I64 ← fold(((t, n), y) ↦ (t + y, n + 1), (0, 0), xs).0",
        "main(xs: Seq I64) → I64 ← fold((a, _) ↦ a + 1, 0, xs)",
        "main(xs: Seq I64) → Result I64 String ← tryFold((a, y) ↦ if y > 9 then Err(\"big\") else Ok(a + y), 0, xs)",
        "main(xs: Seq (Seq I64)) → I64 ← fold((a, ys) ↦ fold((b, y) ↦ b + y, a, ys), 0, xs)",
        "main(xs: Seq I64) → Map I64 I64 ← fold((m, y) ↦ mapInsert(y, y, m), mapFromEntries([(0, 0)]), xs)",
        "main(xs: Seq I64) → Option I64 ← fold((best, y) ↦ match best\n    None → Some(y)\n    Some(b) → if y > b then Some(y) else best, None(), xs)",
        "use std.seq (append, scanWithSeed)\nmain(xs: Seq I64) → Seq I64 ← append(fold((all, y) ↦ append(all, [y]), [9], xs), scanWithSeed((a, y) ↦ a + y, 100, xs))",
        "step(r: Result I64 String, x: I64) → Result I64 String ← if x > 5 then Err(\"big\") else r\nmain(xs: Seq I64) → Result I64 String ← fold((s, x) ↦ (step(s.0, x), s.1 + 1), (Ok(0), 0), xs).0",
        "main(xs: Seq I64) → (I64, Seq I64) ← fold((s, y) ↦ (s.0 + 1, xs), (0, xs), xs)",
    ] {
        // `match` in a lambda needs its own function.
        let source = source.replace(
            "fold((best, y) ↦ match best\n    None → Some(y)\n    Some(b) → if y > b then Some(y) else best, None(), xs)",
            "fold((best, y) ↦ Some(getOr(best, y)), None(), xs)",
        );
        checks(&source);
    }
}

#[test]
fn nested_loops_change_their_type_in_reasonable_time() {
    let mut body = "a + x".to_owned();
    for _ in 0..14 {
        body = format!("a + fold((a, _) ↦ {body}, 0, [1])");
    }
    checks(&format!(
        "main(x: I64) → I64 ← fold((a, _) ↦ {body}, 0, [1])"
    ));
}

#[test]
fn helpers_without_types_work_on_either() {
    for source in [
        // Only the function that they call has an I64.
        "add(x: I64, y: I64) → I64 ← x + y\nmain(z: Bool) → Bool ← add(1, 2) = 3",
        "add(x: I64, y: I64) → I64 ← x + y\nmain(z: Bool) → Seq Bool ← map(n ↦ add(n, 2) > n, [1, 2])",
        "id(x: Type a) → Type a ← x\nmain(x: I64) → I64 ← id(x) + id(1)",
        "both(a: Type t, b: Type t) → Seq (Type t) ← [a, b]\nmain(x: I64) → (Seq I64, Seq I64) ← (both(1, x), both(x, 2))",
        "twice(f: (Type a → Type a), x: Type a) → Type a ← f(f(x))\nmain(x: I64) → I64 ← twice(y ↦ y × 2 + x, x)",
        "double(x) ← x × 2\nmain(x: I64, n: Int) → (I64, Int) ← (double(x), double(n))",
        "use std.math (remainder, modulo, gcd, powerInt, max)\nmain(x: I64) → I64 ← remainder(x, 3) + modulo(7, x) + gcd(x, 6) + powerInt(x, 2) + max(x, 0)",
        "use std.math (tryToI64)\nmain(n: Int) → Option I64 ← tryToI64(n)",
        "use std.seq (append, enumerate, count, repeat, takeLast)\nmain(xs: Seq I64) → (Seq I64, Seq (Int, I64), Int) ← (append(xs, [9]), enumerate(xs), count(y ↦ y > 1, xs))",
        "run(f: (Type s × Type a → Type s), seed: Type s, xs: Seq (Type a)) → Type s ← fold(f, seed, xs)\nmain(xs: Seq I64) → I64 ← run((s, x) ↦ ⟨n: s.n + x⟩, ⟨n: 0⟩, xs).n",
    ] {
        checks(source);
    }
}

/// The signatures of these functions say Int (bn-1bol6).
#[test]
fn library_functions_with_an_int_signature_take_i64() {
    let uses = "use std.math (gcd, modulo, powerInt)\nuse std.seq (append, range)\n";
    for main in [
        "main(x: I64) → (I64, I64) ← (powerInt(2, x), powerInt(x, 2))",
        "main(x: I64) → I64 ← gcd(length([1]), x) + gcd(3, 3) + x",
        "main(x: I64, n: Int) → (I64, Int) ← (modulo(x, 3), modulo(n, 3))",
        "main(x: I64) → I64 ← fold(gcd, 12, [x, 18])",
        "main(x: I64) → (Seq I64, Seq I64) ← (0..<x, 1..=5)",
        "main(x: I64) → Seq I64 ← append(1..<3, [x])",
        "main(x: I64) → I64 ← x + sum(0..<4)",
        "main(x: I64) → Seq I64 ← map(i ↦ i + x, 0..<3)",
        "main(x: I64, n: Int) → I64 ← if n > 1 then gcd(4, 6) else x",
    ] {
        checks(&format!("{uses}{main}"));
    }
    for (main, message) in [
        (
            "main(x: I64, n: Int) → I64 ← modulo(x, n)",
            "modulo cannot mix I64 and Int; write modulo(x, toI64(n)) or modulo(toInt(x), n)",
        ),
        (
            "main(x: I64, n: Int) → I64 ← powerInt(n, x)",
            "write powerInt(toI64(n), x) or powerInt(n, toInt(x))",
        ),
        (
            "main(x: I64, n: Int) → Seq I64 ← x..<n",
            "range cannot mix I64 and Int; write x..<toI64(n) or toInt(x)..<n",
        ),
        (
            "main(x: I64, n: Int) → Seq I64 ← n..=x",
            "write toI64(n)..=x or n..=toInt(x)",
        ),
        // As without an I64 in the program.
        ("main(x: I64) → I64 ← gcd(2.5, x)", "expected Int, got F64"),
        ("main(x: Int) → Int ← gcd(2.5, 2)", "expected Int, got F64"),
    ] {
        refuses(&format!("{uses}{main}"), message);
    }
}

#[test]
fn mixing_is_refused_with_both_ways_to_write_it() {
    for (source, message) in [
        (
            "main(x: I64, n: Int) → I64 ← x + n",
            "add cannot mix I64 and Int; write x + toI64(n) or toInt(x) + n",
        ),
        (
            "main(x: I64, n: Int) → I64 ← n - x",
            "write toI64(n) - x or n - toInt(x)",
        ),
        (
            "main(x: I64, n: Int) → I64 ← quotient(x, n)",
            "write quotient(x, toI64(n)) or quotient(toInt(x), n)",
        ),
        (
            "main(x: I64, n: Int) → F64 ← x ÷ n",
            "write x ÷ toI64(n) or toInt(x) ÷ n",
        ),
        (
            "main(x: I64, n: Int) → Bool ← x < n",
            "write x < toI64(n) or toInt(x) < n",
        ),
        (
            "main(x: I64, n: Int) → Bool ← x = n",
            "write x = toI64(n) or toInt(x) = n",
        ),
        (
            "main(x: I64, n: Int) → I64 ← if x > 1 then x else n",
            "write toI64(n) or toInt(x)",
        ),
        (
            "main(x: I64, n: Int) → Seq I64 ← [x, n]",
            "write toI64(n) or toInt(x)",
        ),
        ("main(x: I64) → Int ← x", "write toInt(x)"),
        ("main(n: Int) → I64 ← n", "write toI64(n)"),
        ("main(xs: Seq I64) → Seq Int ← xs", "write map(toInt, xs)"),
        (
            "main(x: I64, n: Int) → Bool ← containsKey(n, mapFromEntries([(x, 1)]))",
            "write toI64(n)",
        ),
        (
            "main(x: I64, xs: Seq Int) → Seq I64 ← map(y ↦ y + x, xs)",
            "write toI64(y) + x or y + toInt(x)",
        ),
        (
            "main(x: I64, xs: Seq Int) → I64 ← fold((a, y) ↦ a + y, x, xs)",
            "write a + toI64(y) or toInt(a) + y",
        ),
        (
            "type T ← Leaf(I64)\nmain(n: Int) → T ← Leaf(n)",
            "write toI64(n)",
        ),
        (
            "both(a: Type t, b: Type t) → Seq (Type t) ← [a, b]\nmain(x: I64, n: Int) → Seq I64 ← both(n, x)",
            "write toInt(x)",
        ),
        (
            "main(x: I64) → I64 ← x + 9223372036854775808",
            "out of range",
        ),
        (
            "main(xs: Vec I64 n, ys: Vec Int n) → I64 ← sum(xs × ys)",
            "cannot mix Int and I64",
        ),
        ("main(xs: Vec I64 n) → Int ← sum(xs)", "write toInt"),
        // The name of a function is not a value.
        (
            "limit() → Int ← 10\nmain(x: I64) → I64 ← limit()",
            "write toI64(…)",
        ),
        // A result that a signature calls Int can be any Int.
        (
            "limit() → Int ← 10\nmain(x: I64) → I64 ← x + limit()",
            "cannot mix I64 and Int",
        ),
        (
            "more(n: Int, x: I64) → I64 ← n + x\nmain(x: I64) → I64 ← more(1, x)",
            "write toI64(n) + x or n + toInt(x)",
        ),
    ] {
        refuses(source, message);
    }
}

#[test]
fn planned_types_say_so_unless_the_program_has_its_own() {
    for name in source::PLANNED {
        let message = format!("{name} is not available yet; use Int or I64");
        refuses(&format!("main(x: {name}) → Int ← 1"), &message);
        refuses(&format!("main(xs: Seq {name}) → Int ← 1"), &message);
        refuses(&format!("main(x: Int) → Int ← to{name}(x)"), &message);
        checks(&format!(
            "type {name} ← A(Int) | B\nmain(x: Int) → {name} ← if x > 1 then A(x) else B()"
        ));
        checks(&format!("main(x: Int) → ⟨{name}: Int⟩ ← ⟨{name}: x⟩"));
    }
    checks("type I64 ← A(Int) | B\nmain(x: Int) → I64 ← if x > 1 then A(x) else B()");
}

#[test]
fn cuda_refuses_i64() {
    for source in [
        "main : Vec I64 n → I64\nmain(xs) ← xs → sum\n",
        "main : Matrix I64 m k × Matrix I64 k n → Matrix I64 m n\nmain(a, b) ← einsum[ik,kj→ij](a, b)\n",
    ] {
        let program = crate::composite::Program::parse(source).unwrap();
        let error = program.ptx(false).unwrap_err();
        assert!(error.contains("not on I64; use --target cpu"), "{error}");
        let error = program.gpu_rust("cuda").unwrap_err();
        assert!(error.contains("not on I64; use --target cpu"), "{error}");
    }
}

#[test]
fn durable_frames_give_i64_its_own_tag() {
    use crate::durable::Codec;
    let tag = serde_json::to_value(Codec::I64).unwrap();
    let int = serde_json::to_value(Codec::Int { bounds: None }).unwrap();
    assert_eq!(tag, serde_json::json!({"type": "i64"}));
    assert_ne!(tag["type"], int["type"]);
    assert!(matches!(serde_json::from_value(tag).unwrap(), Codec::I64));
}

// structured conflict at tests/native_exact.rs
// base blob: cec7ae347208359b118b0ca45544e6a132c45873
// side epoch blob: 3abd41fb69ebdf4f7fccdc0e83648fa9a0e97108
// side large-ints blob: 480adeebbece6ad32097d9bb4f6d9c69cd86517a

//! Arithmetic between F64 and whole numbers, in packaged Cranelift and LLVM
//! builds. An Int converts by itself only if that is always exact (bn-264m9),
//! and `÷` of two whole numbers rounds only the quotient.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, Program, each, text};

const ITEMS: &[&str] = &["[[1,2]]", "[[]]", "[[1e308,-0.0]]", "[[0]]"];

fn build<'a>(packaged: &Packaged, name: &'a str, source: &str) -> Program<'a> {
    Program {
        stock: false,
        ..packaged.program(name, source)
    }
}

#[test]
fn a_length_or_a_small_range_converts() {
    let seq = |body: &str| format!("main(xs) : Seq F64 → Seq F64 ← {body}\n");
    let ranged = |body: &str| {
        format!(
            "main(xs, k) : Seq F64 × Int[-9007199254740992..9007199254740992] → Seq F64 ← {body}\n"
        )
    };
    let edges: &[&str] = &["[[0.5,3],9007199254740992]", "[[0.5,3],-9007199254740992]"];
    let cases: &[(&str, String, &[&str])] = &[
        ("length", seq("xs ÷ length(xs)"), ITEMS),
        ("left", seq("length(xs) ÷ xs"), ITEMS),
        ("less", seq("xs × (1 - 2 × length(xs))"), ITEMS),
        ("named", seq("\n  n ← length(xs) - 1\n  xs ÷ n"), ITEMS),
        ("edge", seq("xs × 9007199254740992"), ITEMS),
        ("range", ranged("xs × k"), edges),
        (
            "vector",
            "main(a) : Vec F64 n → Bool ← sum(a ÷ length(a)) > 1\n".into(),
            &["[[1,2]]", "[[]]"],
        ),
        ("index", seq("map(i ↦ xs[i] × i, 0..<length(xs))"), ITEMS),
        (
            "numbered",
            "use std.seq as seq\nmain(xs) : Seq F64 → Seq F64 ← map(((i, x)) ↦ x × i, seq.enumerate(xs))\n".into(),
            ITEMS,
        ),
        ("counted", seq("xs × fold((n, x) ↦ n + 1, 0, xs)"), ITEMS),
        ("branch", seq("xs × (if length(xs) > 1 then 3 else -4)"), ITEMS),
        (
            "bytes",
            "main(xs, b) : Seq F64 × Bytes → Seq F64 ← xs × b[0]\n".into(),
            &["[[0.5,3],[7]]", "[[0.5,3],[255]]"],
        ),
    ];
    let packaged = Packaged::new();
    each(cases, |(name, source, inputs)| {
        let inputs: Vec<_> = inputs.iter().map(|&input| ("", input)).collect();
        packaged.compare(&build(&packaged, name, source), &inputs);
    });
}

fn refused(source: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    std::fs::write(&file, source).unwrap();
    let mut check = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"));
    let output = check.arg("check").arg(&file).output().unwrap();
    assert!(!output.status.success(), "accepted: {source}");
    let place = format!("{}:", dir.path().join("main.tes").display());
    text(&output.stderr).replace(&place, "")
}

/// Each message names the operand and what to write around it.
#[test]
<<<<<<< epoch (current)
fn any_other_whole_number_needs_a_conversion() {
    let why = "since an F64 cannot hold every whole number above 2^53, and an Int can be larger";
    for (source, message) in [
        (
            "main(x: F64, n: Int) → F64 ← x × n\n",
            format!("line 1: multiply cannot mix Int and F64, {why}; write toF64(n)"),
||||||| base
fn any_other_int_converts_and_may_warn() {
    let real = "main(xs, k) : Seq F64 × Int → Seq F64 ←";
    let ints = "main(xs, ys) : Seq Int × Seq Int → Seq F64 ←";
    // The Int that each input warns about, if any.
    type Inputs = &'static [(&'static str, Option<&'static str>)];
    let cases: &[(&str, String, Inputs)] = &[
        (
            "number",
            format!("{real} xs × k\n"),
            &[
                ("[[1],2]", None),
                ("[[1,0.5],9007199254740993]", Some("9007199254740993")),
                ("[[1],-9223372036854775808]", Some("-9223372036854775808")),
                ("[[],9007199254740993]", None),
                ("[[1e308],9007199254740993]", None),
            ],
        ),
        (
            "constant",
            format!("{real} 9007199254740993 - xs\n"),
            &[("[[1],2]", Some("9007199254740993")), ("[[],2]", None)],
        ),
        (
            "past",
            format!("{real} xs + (length(xs) + 9007199254740992)\n"),
            &[("[[1],2]", Some("9007199254740993")), ("[[],2]", None)],
        ),
        (
            "below",
            format!("{real} xs + (-9007199254740992 - length(xs))\n"),
            &[("[[1],2]", Some("-9007199254740993")), ("[[],2]", None)],
        ),
        (
            "partly",
            format!("{real} xs + (length(xs) - k)\n"),
            &[
                ("[[1],2]", None),
                ("[[1],-9007199254740991]", None),
                ("[[1],-9007199254740992]", Some("9007199254740993")),
                ("[[1],9007199254740994]", Some("-9007199254740993")),
                ("[[1],-9223372036854775807]", None),
            ],
        ),
        (
            "sequence",
            format!("{ints} xs ÷ length(xs)\n"),
            &[
                ("[[1],[2]]", None),
                (
                    "[[1,9007199254740993,9007199254740995],[]]",
                    Some("9007199254740993"),
                ),
                ("[[],[]]", None),
            ],
        ),
        (
            "both",
            format!("{ints} xs ÷ ys\n"),
            &[
                ("[[1],[2]]", None),
                ("[[1,2],[3,9007199254740993]]", Some("9007199254740993")),
                (
                    "[[1,9007199254740995],[9007199254740993,3]]",
                    Some("9007199254740993"),
                ),
                ("[[9007199254740993],[0]]", None),
                ("[[9007199254740993],[1,2]]", None),
            ],
=======
fn any_other_whole_number_needs_a_conversion() {
    let why = "since an F64 cannot hold every whole number above 2^53, and an Int can be larger";
    for (source, message) in [
        (
            "main(x: F64, n: Int) → F64 ← x × n\n",
            format!("line 1: multiply cannot mix Int and F64, {why}; write toF64(n)"),
        ),
        (
            "main(xs: Seq Int) → Seq F64 ← xs - 0.5\n",
            format!("line 1: subtract cannot mix Seq Int and F64, {why}; write map(toF64, xs)"),
        ),
        (
            "main(a: Vec F64 n, b: Vec Int n) → Bool ← sum(a × b) > 3\n",
            "write stack(map(toF64, b))".into(),
        ),
        (
            "main(m: Matrix Int 2 2, s: String) → (Matrix F64 2 2, String) ← (m + 0.5, s)\n",
            "write stack(map(i ↦ map(toF64, m[i]), 0..<length(m)))".into(),
        ),
        (
            "main(p: ⟨size: Int ∥ rate: F64⟩) → F64 ← p.rate × p.size\n",
            "write toF64(p.size)".into(),
        ),
        ("main(x: F64, n: Int) → F64 ← (n + 1) ÷ x\n", "write toF64(n + 1)".into()),
        ("main(x: F64, n: I64) → F64 ← x × n\n", "an I64 can be larger; write toF64(n)".into()),
        (
            "main(x: F64) → F64 ← x + 9007199254740993\n",
            "no F64 is exactly 9007199254740993; write toF64(9007199254740993)".into(),
>>>>>>> large-ints (workspace changes)
        ),
        // One number more than an F64 is sure to hold.
        ("main(x: F64, n: Int[0..9007199254740993]) → F64 ← x + n\n", "write toF64(n)".into()),
        ("main(xs: Seq F64) → Seq F64 ← xs + (length(xs) + 9007199254740992)\n", "write toF64(…)".into()),
        ("main(n: Int) → Seq F64 ← map(i ↦ i × 0.5, 0..<n)\n", "write toF64(i)".into()),
        // What a caller passes proves nothing about a declared Int.
        ("f(k: Int, x: F64) → F64 ← k × x\nmain(x: F64) → F64 ← f(3, x)\n", "write toF64(k)".into()),
        // A program on one integer vector.
        (
<<<<<<< epoch (current)
            "main(xs: Seq Int) → Seq F64 ← xs - 0.5\n",
            format!("line 1: subtract cannot mix Seq Int and F64, {why}; write map(toF64, xs)"),
        ),
        (
            "main(a: Vec F64 n, b: Vec Int n) → Bool ← sum(a × b) > 3\n",
            "write stack(map(toF64, b))".into(),
        ),
        (
            "main(m: Matrix Int 2 2, s: String) → (Matrix F64 2 2, String) ← (m + 0.5, s)\n",
            "write stack(map(i ↦ map(toF64, m[i]), 0..<length(m)))".into(),
        ),
        (
            "main(p: ⟨size: Int ∥ rate: F64⟩) → F64 ← p.rate × p.size\n",
            "write toF64(p.size)".into(),
        ),
        (
            "main(x: F64, n: Int) → F64 ← (n + 1) ÷ x\n",
            "write toF64(n + 1)".into(),
        ),
        (
            "main(x: F64, n: I64) → F64 ← x × n\n",
            "an I64 can be larger; write toF64(n)".into(),
        ),
        (
            "main(x: F64) → F64 ← x + 9007199254740993\n",
            "no F64 is exactly 9007199254740993; write toF64(9007199254740993)".into(),
        ),
        // One number more than an F64 is sure to hold.
        (
            "main(x: F64, n: Int[0..9007199254740993]) → F64 ← x + n\n",
            "write toF64(n)".into(),
        ),
        (
            "main(xs: Seq F64) → Seq F64 ← xs + (length(xs) + 9007199254740992)\n",
            "write toF64(…)".into(),
||||||| base
            "vector",
            "main(a, b) : Vec F64 n × Vec Int n → Bool ← sum(a × b) > 3\n".into(),
            &[
                ("[[1],[2]]", None),
                ("[[1,1],[2,-9007199254740993]]", Some("-9007199254740993")),
                ("[[],[]]", None),
            ],
=======
            "mean ← sum ÷ length\nvariance(xs) ←\n  μ ← mean xs\n  mean ((xs - μ)²)\n",
            format!("line 4: subtract cannot mix Vec Int and F64, {why}; write map(toF64, xs)"),
>>>>>>> large-ints (workspace changes)
        ),
<<<<<<< epoch (current)
        (
            "main(n: Int) → Seq F64 ← map(i ↦ i × 0.5, 0..<n)\n",
            "write toF64(i)".into(),
        ),
        // What a caller passes proves nothing about a declared Int.
        (
            "f(k: Int, x: F64) → F64 ← k × x\nmain(x: F64) → F64 ← f(3, x)\n",
            "write toF64(k)".into(),
        ),
        // A program on one integer vector.
        (
            "mean ← sum ÷ length\nvariance(xs) ←\n  μ ← mean xs\n  mean ((xs - μ)²)\n",
            format!("line 4: subtract cannot mix Vec Int and F64, {why}; write map(toF64, xs)"),
        ),
        (
            "f(xs) ←\n  μ ← sum xs ÷ length xs\n  total ← sum xs\n  total - μ\n",
            "write toF64(total)".into(),
        ),
        (
            "main(xs: Vec I64 n) → Vec F64 n ← xs - sum(xs) ÷ length(xs)\n",
            "cannot mix Vec I64 and F64, since an F64 cannot hold every whole number above 2^53, and an I64 can be larger; write map(toF64, xs)".into(),
        ),
    ] {
        let error = refused(source);
        assert!(error.contains(&message), "{source}{error}");
    }
    // Each place has its own line.
    let error =
        refused("main(x: F64, n: Int, k: Int) → F64 ←\n  a ← x × n\n  b ← a + k\n  a - b\n");
    let lines: Vec<_> = error
        .lines()
        .filter(|line| line.contains("cannot mix"))
        .collect();
    assert!(
        matches!(lines[..], [first, second]
            if first.contains("line 2: ") && first.ends_with("write toF64(n)")
                && second.contains("line 3: ") && second.ends_with("write toF64(k)")),
        "{error}"
    );
}

/// The nearest F64 to an exact quotient, ties to even, found by comparing whole
/// numbers and not by dividing.
fn is_nearest(n: i64, d: i64, quotient: f64) -> bool {
    if n == 0 {
        return quotient == 0.0;
    }
    // quotient = mantissa × 2^exponent, and its neighbours are one unit away.
    let bits = quotient.abs().to_bits();
    let mantissa = u128::from(bits & ((1 << 52) - 1) | 1 << 52);
    let exponent = (bits >> 52) as i32 - 1075;
    // Compare 2 × n with (2 × mantissa ± 1) × 2^exponent × d.
    let (n, d) = (
        u128::from(n.unsigned_abs()) * 2,
        u128::from(d.unsigned_abs()),
    );
    let compare = |half: u128| {
        // Both sides have at most 128 bits once their common zeros are gone.
        let (mut left, mut right) = (n, half * d);
        let (l, r) = (left.trailing_zeros(), right.trailing_zeros());
        (left, right) = (left >> l, right >> r);
        let shift = l as i32 - (r as i32 + exponent);
        let sizes = |left: u128, right: u128| {
            let size = |x: u128| 128 - x.leading_zeros() as i32;
            (size(left) + shift).cmp(&size(right)).then_with(|| {
                let left = left << left.leading_zeros();
                left.cmp(&(right << right.leading_zeros()))
            })
        };
        sizes(left, right)
    };
    let (below, above) = (compare(2 * mantissa - 1), compare(2 * mantissa + 1));
    let even = mantissa % 2 == 0;
    (below.is_gt() || even && below.is_eq()) && (above.is_lt() || even && above.is_eq())
}

/// One rounding, for single numbers, sequences, I64 and integer vectors.
#[test]
fn quotients_are_rounded_once() {
    let edges = [
        1,
        2,
        3,
        7,
        (1 << 53) - 1,
        1 << 53,
        (1 << 53) + 1,
        (1 << 54) + 2,
        i64::MAX - 1,
        i64::MAX,
||||||| base
=======
        ("f(xs) ←\n  μ ← sum xs ÷ length xs\n  total ← sum xs\n  total - μ\n", "write toF64(total)".into()),
    ] {
        let error = refused(source);
        assert!(error.contains(&message), "{source}{error}");
    }
    // Each place has its own line.
    let error = refused(
        "main(x: F64, n: Int, k: Int) → F64 ←\n  a ← x × n\n  b ← a + k\n  a - b\n",
    );
    let lines: Vec<_> = error.lines().filter(|line| line.contains("cannot mix")).collect();
    assert!(
        matches!(lines[..], [first, second]
            if first.contains("line 2: ") && first.ends_with("write toF64(n)")
                && second.contains("line 3: ") && second.ends_with("write toF64(k)")),
        "{error}"
    );
}

/// The nearest F64 to an exact quotient, ties to even, found by comparing whole
/// numbers and not by dividing.
fn is_nearest(n: i64, d: i64, quotient: f64) -> bool {
    if n == 0 {
        return quotient == 0.0;
    }
    // quotient = mantissa × 2^exponent, and its neighbours are one unit away.
    let bits = quotient.abs().to_bits();
    let mantissa = u128::from(bits & ((1 << 52) - 1) | 1 << 52);
    let exponent = (bits >> 52) as i32 - 1075;
    // Compare 2 × n with (2 × mantissa ± 1) × 2^exponent × d.
    let (n, d) = (u128::from(n.unsigned_abs()) * 2, u128::from(d.unsigned_abs()));
    let compare = |half: u128| {
        // Both sides have at most 128 bits once their common zeros are gone.
        let (mut left, mut right) = (n, half * d);
        let (l, r) = (left.trailing_zeros(), right.trailing_zeros());
        (left, right) = (left >> l, right >> r);
        let shift = l as i32 - (r as i32 + exponent);
        let sizes = |left: u128, right: u128| {
            let size = |x: u128| 128 - x.leading_zeros() as i32;
            (size(left) + shift).cmp(&size(right)).then_with(|| {
                let left = left << left.leading_zeros();
                left.cmp(&(right << right.leading_zeros()))
            })
        };
        sizes(left, right)
    };
    let (below, above) = (compare(2 * mantissa - 1), compare(2 * mantissa + 1));
    let even = mantissa % 2 == 0;
    (below.is_gt() || even && below.is_eq()) && (above.is_lt() || even && above.is_eq())
}

/// One rounding, for single numbers, sequences, I64 and integer vectors.
#[test]
fn quotients_are_rounded_once() {
    let edges = [1, 2, 3, 7, (1 << 53) - 1, 1 << 53, (1 << 53) + 1, (1 << 54) + 2, i64::MAX - 1, i64::MAX];
    let edges = || edges.iter().flat_map(|&x: &i64| [x, -x]).chain([0, i64::MIN]);
    let mut pairs: Vec<_> = edges()
        .flat_map(|n| edges().filter(|&d| d != 0).map(move |d| (n, d)))
        .collect();
    let mut seed = 264_u64;
    let mut next = || {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        seed ^ seed >> 32
    };
    for _ in 0..1000 {
        pairs.push((next() as i64, next() as i64 >> (next() % 63)));
        // Close to, or at, the middle of two F64.
        let d = (next() % 511 + 1) as i64;
        let middle = (next() % (1 << 52) * 2 + (1 << 53) + 1) as i64;
        pairs.push((middle * d + (next() % 3) as i64 - 1, d << (next() % 40)));
    }
    pairs.retain(|&(_, d)| d != 0);
    let list = |side: fn(&(i64, i64)) -> i64| {
        let items: Vec<_> = pairs.iter().map(|pair| side(pair).to_string()).collect();
        format!("[{}]", items.join(","))
    };
    let input = format!("[{},{}]", list(|pair| pair.0), list(|pair| pair.1));
    let zero = "[[1,9007199254740993],[3,0]]";
    let single = "map(i ↦ a[i] ÷ b[i], 0..<length(a))";
    let cases = [
        ("sequences", "Seq Int × Seq Int", "a ÷ b"),
        ("numbers", "Seq Int × Seq Int", single),
        ("sized", "Seq I64 × Seq I64", "a ÷ b"),
        ("sized-numbers", "Seq I64 × Seq I64", single),
>>>>>>> large-ints (workspace changes)
    ];
    let edges = || {
        edges
            .iter()
            .flat_map(|&x: &i64| [x, -x])
            .chain([0, i64::MIN])
    };
    let mut pairs: Vec<_> = edges()
        .flat_map(|n| edges().filter(|&d| d != 0).map(move |d| (n, d)))
        .collect();
    let mut seed = 264_u64;
    let mut next = || {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        seed ^ seed >> 32
    };
    for _ in 0..1000 {
        pairs.push((next() as i64, next() as i64 >> (next() % 63)));
        // Close to, or at, the middle of two F64.
        let d = (next() % 511 + 1) as i64;
        let middle = (next() % (1 << 52) * 2 + (1 << 53) + 1) as i64;
        pairs.push((middle * d + (next() % 3) as i64 - 1, d << (next() % 40)));
    }
    pairs.retain(|&(_, d)| d != 0);
    let list = |side: fn(&(i64, i64)) -> i64| {
        let items: Vec<_> = pairs.iter().map(|pair| side(pair).to_string()).collect();
        format!("[{}]", items.join(","))
    };
    let input = format!("[{},{}]", list(|pair| pair.0), list(|pair| pair.1));
    let zero = "[[1,9007199254740993],[3,0]]";
    let single = "map(i ↦ a[i] ÷ b[i], 0..<length(a))";
    let cases = [
        ("sequences", "Seq Int × Seq Int", "a ÷ b"),
        ("numbers", "Seq Int × Seq Int", single),
        ("sized", "Seq I64 × Seq I64", "a ÷ b"),
        ("sized-numbers", "Seq I64 × Seq I64", single),
    ];
    let packaged = Packaged::new();
<<<<<<< epoch (current)
    each(&cases, |(name, types, body)| {
        let source = format!("main(a, b) : {types} → Seq F64 ← {body}\n");
        let program = packaged.program(name, &source);
        let found = packaged.compare(&program, &[("", &input), ("", zero), ("", "[[],[]]")]);
        let output = text(&found[0].stdout);
        let items = output.split(['[', ']']).nth(1).unwrap().split(", ");
        let quotients: Vec<f64> = items.map(|item| item.parse().unwrap()).collect();
        assert_eq!(quotients.len(), pairs.len());
        for (&(n, d), &quotient) in pairs.iter().zip(&quotients) {
            assert!(is_nearest(n, d, quotient), "{name}: {n} ÷ {d} = {quotient}");
            assert_eq!(
                quotient.is_sign_negative(),
                (n < 0) != (d < 0),
                "{name}: {n} ÷ {d}"
            );
||||||| base
    each(cases, |(name, source, inputs)| {
        let cases: Vec<_> = inputs.iter().map(|&(input, _)| ("", input)).collect();
        let found = packaged.compare(&build(&packaged, name, source), &cases);
        for ((input, warned), output) in inputs.iter().zip(&found) {
            let errors = text(&output.stderr);
            match warned {
                Some(int) => {
                    let warning = format!("Int {int} may lose precision");
                    assert_eq!(
                        errors.matches("may lose").count(),
                        1,
                        "{name} {input}: {errors}"
                    );
                    assert!(errors.contains(&warning), "{name} {input}: {errors}");
                }
                None => assert!(!errors.contains("may lose"), "{name} {input}: {errors}"),
            }
=======
    each(&cases, |(name, types, body)| {
        let source = format!("main(a, b) : {types} → Seq F64 ← {body}\n");
        let program = packaged.program(name, &source);
        let found = packaged.compare(&program, &[("", &input), ("", zero), ("", "[[],[]]")]);
        let output = text(&found[0].stdout);
        let items = output.split(['[', ']']).nth(1).unwrap().split(", ");
        let quotients: Vec<f64> = items.map(|item| item.parse().unwrap()).collect();
        assert_eq!(quotients.len(), pairs.len());
        for (&(n, d), &quotient) in pairs.iter().zip(&quotients) {
            assert!(is_nearest(n, d, quotient), "{name}: {n} ÷ {d} = {quotient}");
            assert_eq!(quotient.is_sign_negative(), (n < 0) != (d < 0), "{name}: {n} ÷ {d}");
>>>>>>> large-ints (workspace changes)
        }
        assert!(text(&found[1].stderr).contains("division by zero"));
    });
<<<<<<< epoch (current)
    // Every kernel of an integer vector: a sum by a length, and a vector by a
    // number and by a vector.
    let source =
        "f(xs) ← ⟨mean: sum xs ÷ length xs ∥ share: xs ÷ sum xs ∥ turned: xs ÷ (xs → reverse)⟩\n";
    let program = Program {
        stock: true,
        ..build(&packaged, "vector", source)
    };
    packaged.compare(
        &program,
        &[
            ("", "9007199254740993 9007199254740995 1"),
            ("", "9223372036854775807 -9223372036854775807 3"),
            ("", "-9223372036854775808 3 7"),
            ("", "1 2 3"),
            ("", "1 0 -1"),
        ],
    );
||||||| base
=======
    // Every kernel of an integer vector: a sum by a length, and a vector by a
    // number and by a vector.
    let source = "f(xs) ← ⟨mean: sum xs ÷ length xs ∥ share: xs ÷ sum xs ∥ turned: xs ÷ (xs → reverse)⟩\n";
    let program = Program {
        stock: true,
        ..build(&packaged, "vector", source)
    };
    packaged.compare(
        &program,
        &[
            ("", "9007199254740993 9007199254740995 1"),
            ("", "9223372036854775807 -9223372036854775807 3"),
            ("", "-9223372036854775808 3 7"),
            ("", "1 2 3"),
            ("", "1 0 -1"),
        ],
    );
>>>>>>> large-ints (workspace changes)
}

/// A conversion that the program writes rounds to the nearest F64.
#[test]
fn written_conversions_build() {
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "number",
            "main(xs, k) : Seq F64 × Int → Seq F64 ← xs × toF64(k)\n",
            &["[[0.5],9007199254740993]"],
        ),
        (
            "both",
            "main(xs, ys) : Seq Int × Seq Int → Seq F64 ← map(toF64, xs) ÷ map(toF64, ys)\n",
            &["[[1,2],[2,3]]", "[[1,2],[2,0]]", "[[1],[2,3]]"],
        ),
        (
            "vector",
            "main(a, b) : Vec F64 n × Vec Int n → Bool ← sum(a × stack(map(toF64, b))) > 3\n",
            &["[[1,2],[3,4]]", "[[],[]]"],
        ),
    ];
    let packaged = Packaged::new();
    each(cases, |(name, source, inputs)| {
        let inputs: Vec<_> = inputs.iter().map(|&input| ("", input)).collect();
        packaged.compare(&build(&packaged, name, source), &inputs);
    });
}

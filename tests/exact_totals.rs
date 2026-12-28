//! `sum` and `product` of whole numbers stop only if the result does not fit in
//! 64 bits, the same in `run`, in native code and in code made with Rust.

#[path = "support/builds.rs"]
mod builds;

use std::{
    fmt::Write as _,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

const MAX: i64 = i64::MAX;
const MIN: i64 = i64::MIN;

/// Where programs run: the interpreter if it has no binary.
struct Target {
    name: &'static str,
    binary: Option<PathBuf>,
}

struct Program {
    source: PathBuf,
    targets: Vec<Target>,
    _dir: tempfile::TempDir,
}

fn pipe(command: &mut Command, input: &str) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

impl Program {
    fn new(source: &str, backends: &[&'static str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("main.tes");
        std::fs::write(&file, source).unwrap();
        let mut targets = vec![Target {
            name: "run",
            binary: None,
        }];
        for name in backends {
            let binary = dir.path().join(name);
            let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
                .args(["build", "--backend", name])
                .args([file.as_path(), Path::new("-o"), &binary])
                .output()
                .unwrap();
            let error = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{name}\n{source}{error}");
            targets.push(Target {
                name,
                binary: Some(binary),
            });
        }
        Self {
            source: file,
            targets,
            _dir: dir,
        }
    }

    /// The printed result, or the first line of the message.
    fn on(&self, target: &Target, input: &str) -> Result<String, String> {
        let output = match &target.binary {
            Some(binary) => pipe(&mut Command::new(binary), input),
            None => {
                let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
                pipe(command.arg("run").arg(&self.source).arg("-"), input)
            }
        };
        if output.status.success() {
            return Ok(String::from_utf8(output.stdout).unwrap().trim().into());
        }
        let error = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(1), "{}: {error}", target.name);
        Err(error.lines().next().unwrap_or("").into())
    }

    fn printed(&self, target: &Target, input: &str) -> Output {
        let mut command = match &target.binary {
            Some(binary) => Command::new(binary),
            None => {
                let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
                command.arg("run").arg(&self.source).arg("-");
                command
            }
        };
        pipe(command.arg("--stdout"), input)
    }

    fn check(&self, input: &str, expected: Option<i64>, name: &str) {
        for target in &self.targets {
            let found = self.on(target, input);
            let context = format!("{} {input}: {found:?}", target.name);
            match expected {
                Some(total) => assert_eq!(
                    found.as_deref(),
                    Ok(format!("⟨result: {total}⟩").as_str()),
                    "{context}"
                ),
                None => {
                    let words = format!("{name} overflow");
                    let error = found.expect_err(&context);
                    assert!(error.contains(&words), "{context}");
                    assert!(!error.contains("index"), "{context}");
                }
            }
        }
    }
}

fn sum(items: &[i64]) -> Option<i64> {
    let total: i128 = items.iter().map(|&item| i128::from(item)).sum();
    total.try_into().ok()
}

fn product(items: &[i64]) -> Option<i64> {
    if items.contains(&0) {
        return Some(0);
    }
    let size = items.iter().fold(1_u128, |size, item| {
        size.saturating_mul(item.unsigned_abs().into())
    });
    let negative = items.iter().filter(|item| **item < 0).count() % 2 == 1;
    match (size, negative) {
        (..0x8000_0000_0000_0000, false) => Some(size as i64),
        (..=0x8000_0000_0000_0000, true) => Some((size as i64).wrapping_neg()),
        _ => None,
    }
}

fn lists() -> Vec<Vec<i64>> {
    let mut lists = vec![
        vec![],
        vec![MIN],
        vec![MAX, 1, -1],
        vec![MIN, -1, 1],
        vec![MAX, 1],
        vec![MIN, -1],
        vec![MIN, MIN, MAX, MAX, 1, 1],
        vec![MAX, MAX, MAX, MIN, MIN, MIN],
        vec![MIN, MIN],
        vec![MAX, MAX, 2],
        // Exactly 2^63 on the way or at the end.
        vec![1 << 32, 1 << 31],
        vec![1 << 32, 1 << 31, -1],
        vec![1 << 32, 1 << 31, 1, -1, 1],
        vec![1 << 32, 1 << 31, -1, -1],
        vec![1 << 32, 1 << 31, 1, -1, -1, -1],
        vec![MIN, -1, -1],
        vec![MIN, -1, 1],
        vec![-1, MIN],
        vec![-1, -1, MIN],
        vec![1, MIN, 1],
        vec![MIN, 2],
        vec![MIN, MIN, -1],
        // The word wraps to that of 2^63, or to 0.
        vec![1 << 32, 3 << 31],
        vec![1 << 32, 3 << 31, -1],
        vec![1 << 32, 1 << 32],
        vec![1 << 32, 1 << 32, -1, 1],
        vec![MAX, MAX, 0],
        vec![MIN, -1, 0, -1],
        vec![MAX, 2, -1, 0, MAX],
        vec![MAX, MAX, -3, 5, MIN, 7, 0],
        vec![1 << 32, 1 << 31, 0],
        vec![MAX, -1],
        vec![MAX, -1, -1],
    ];
    // Random lists of edge numbers and small ones.
    let edges = [MAX, MIN, MAX - 1, MIN + 1, 1 << 62, -1 << 62, 1 << 32];
    let mut state = 42_u64;
    let mut below = |n: u64| {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) % n
    };
    for _ in 0..24 {
        let count = 1 + below(7);
        let list = (0..count).map(|_| match below(3) {
            0 => edges[below(edges.len() as u64) as usize],
            1 => below(5) as i64 - 2,
            _ => [1, -1][below(2) as usize],
        });
        lists.push(list.collect());
    }
    lists
}

fn words(items: &[i64], between: &str) -> String {
    let items: Vec<_> = items.iter().map(i64::to_string).collect();
    items.join(between)
}

/// The lists that fit go in at once, and each of the others alone.
fn check_sequences(body: &str, name: &str, total: impl Fn(&[i64]) -> Option<i64>) {
    let source = format!("main(xs: Seq I64) → I64 ← {body}\n");
    let one = Program::new(&source, &["cranelift", "llvm"]);
    let source = format!(
        "total(xs: Seq I64) → I64 ← {body}\n\nmain(all: Seq (Seq I64)) → Seq I64 ← map(total, all)\n"
    );
    let all = Program::new(&source, &["cranelift", "llvm"]);
    let (fit, stop): (Vec<_>, _) = lists().into_iter().partition(|list| total(list).is_some());
    let (mut input, mut expected) = (String::new(), vec![]);
    for list in &fit {
        write!(input, ", [{}]", words(list, ", ")).unwrap();
        expected.push(total(list).unwrap());
    }
    let input = format!("[[{}]]", &input[2..]);
    for target in &all.targets {
        let found = all.on(target, &input).unwrap();
        assert_eq!(found, format!("⟨result: {expected:?}⟩"), "{}", target.name);
    }
    for list in &stop {
        one.check(&format!("[[{}]]", words(list, ", ")), None, name);
    }
}

fn check_vectors(body: &str, name: &str, total: impl Fn(&[i64]) -> Option<i64>) {
    let source = format!("main(xs) : Vec I64 n → I64 ← {body}\n");
    let program = Program::new(&source, &builds::backends());
    for list in lists() {
        program.check(&words(&list, " "), total(&list), name);
    }
}

#[test]
fn sums_of_sequences() {
    check_sequences("sum(xs)", "sum", sum);
}

#[test]
fn products_of_sequences() {
    check_sequences("product(xs)", "product", product);
}

#[test]
fn sums_of_mapped_sequences() {
    let least = |items: &[i64]| sum(&items.iter().map(|&x| x.max(-7)).collect::<Vec<_>>());
    check_sequences("sum(map(x ↦ if x > -7 then x else -7, xs))", "sum", least);
}

#[test]
fn products_of_filtered_sequences() {
    let small = |items: &[i64]| {
        let items = items.iter().copied().filter(|&x| x != 0);
        product(&items.collect::<Vec<_>>())
    };
    check_sequences("product(filter(x ↦ x ≠ 0, xs))", "product", small);
}

#[test]
fn sums_of_vectors() {
    check_vectors("sum(xs)", "sum", sum);
}

#[test]
fn products_of_vectors() {
    check_vectors("product(xs)", "product", product);
}

/// Native code adds up in the same loop, if no item fails.
#[test]
fn sums_of_calculated_vectors() {
    let source = "main(xs) : Vec I64 n → I64 ← sum(xs - 1)\n";
    let program = Program::new(source, &builds::backends());
    for list in lists() {
        let less = list.iter().map(|x| x.checked_sub(1)).collect();
        let (expected, name) = match less {
            Some(items) => (sum(&Vec::<i64>::clone(&items)), "sum"),
            None => continue,
        };
        program.check(&words(&list, " "), expected, name);
    }
    // An item that fails comes before the sum.
    let outcomes: Vec<_> = program
        .targets
        .iter()
        .map(|target| program.on(target, &words(&[MAX, MAX, MAX, MIN], " ")))
        .collect();
    for outcome in &outcomes {
        let error = outcome.as_ref().unwrap_err();
        assert!(!error.contains("sum overflow"), "{outcomes:?}");
        assert!(error.contains("index 3"), "{outcomes:?}");
    }
}

/// A formula, so that neither a short stop nor a long range takes long.
#[test]
fn sums_and_products_of_ranges() {
    let sums = Program::new(
        "main(a: Int, b: Int) → Int ← sum(a..=b)\n",
        &["cranelift", "llvm"],
    );
    let products = Program::new(
        "main(a: Int, b: Int) → Int ← product(a..=b)\n",
        &["cranelift", "llvm"],
    );
    for (a, b) in [
        (1, 0),
        (5, -5),
        (3, 3),
        (1, 10),
        (1, 11),
        (-7, 7),
        (-7, 8),
        (0, 4),
        (-4, 0),
        (-5, -1),
        (-4, -1),
        (1, 20),
        (1, 21),
        (-21, -1),
        (2, 21),
        (MAX, MAX),
        (MIN, MIN),
        (MAX - 1, MAX),
        (MIN, MIN + 1),
        (1, 1 << 32),
        (-(1 << 40), 1 << 40),
        (1, 1 << 40),
        // A 0 far away gives 0, however large the product is before it.
        (-100, 100),
        (-1_000_000_000, 1_000_000_000),
        (-1_000_000_000, 0),
        (0, 1_000_000_000),
        (-1_000_000_000, -1),
        (-20, -1),
        (100, -100),
        (MIN, MIN + 1_000_000),
        (MAX - 1_000_000, MAX),
        (-1, MAX - 2),
        (MIN + 2, 0),
    ] {
        // One of two neighbors is even.
        let (first, last) = (i128::from(a), i128::from(b));
        let total = match a <= b {
            true => (first + last) * (last - first + 1) / 2,
            false => 0,
        };
        let some: Vec<_> = (a..=b).take(70).collect();
        let times = match a <= 0 && b >= 0 {
            true => Some(0),
            false => product(&some),
        };
        let input = format!("[{a}, {b}]");
        for (program, expected) in [(&sums, i64::try_from(total).ok()), (&products, times)] {
            for target in &program.targets {
                // Ints have no limit in the interpreter, so a long product
                // takes long there.
                if expected.is_none() && target.binary.is_none() {
                    continue;
                }
                let start = Instant::now();
                let found = program.on(target, &input);
                let context = format!("{} {input}: {found:?}", target.name);
                assert!(start.elapsed() < Duration::from_secs(20), "{context}");
                match expected {
                    Some(total) => {
                        assert_eq!(found, Ok(format!("⟨result: {total}⟩")), "{context}");
                    }
                    None => assert!(found.is_err(), "{context}"),
                }
            }
        }
    }
}

#[test]
fn small_numbers_have_their_own_limit() {
    let program = Program::new(
        "main(xs: Seq U8) → U8 ← product(xs)\n",
        &["cranelift", "llvm"],
    );
    program.check("[[255, 1]]", Some(255), "product");
    program.check("[[200, 200, 0]]", Some(0), "product");
    program.check("[[2, 128]]", None, "product");
}

/// All items come before the sum, so their effects do too.
#[test]
fn effects_of_items_come_before_the_sum_stops() {
    let source = "use std.io (printOrFail as print)\n\nshow(x) ←\n  _ ← print(f\"{x}\")\n  x\n\nmain(xs: Seq I64)\n  → I64\n  effects\n    io.stdout\n  ← sum(map(show, xs))\n";
    let program = Program::new(source, &["cranelift", "llvm"]);
    let input = format!("[[{MAX}, 1, 7]]");
    for target in &program.targets {
        let output = program.printed(target, &input);
        let printed = String::from_utf8(output.stdout).unwrap();
        let error = String::from_utf8(output.stderr).unwrap();
        assert_eq!(
            printed,
            format!("{MAX}\n1\n7\n"),
            "{}: {error}",
            target.name
        );
        assert!(error.contains("sum overflow"), "{}: {error}", target.name);
    }
}

/// An item that fails is reported, though the items before it are already more
/// than 64 bits: the total is only known at the end.
#[test]
fn failing_items_come_before_the_total() {
    let half = (1_i64 << 62) - 1;
    let large = [half, half, half, half, MAX, 1];
    let half = 1_i64 << 32;
    let factors = [half, half, half, MAX, 1];
    for (element, body, items, name) in [
        ("Seq I64", "sum(map(x ↦ x * 2, xs))", &large[..], "sum"),
        (
            "Seq I64",
            "product(map(x ↦ x * 2, xs))",
            &factors,
            "product",
        ),
        (
            "Seq I64",
            "sum(filter(x ↦ x * 2 ≠ 1, map(x ↦ x + 0, xs)))",
            &large,
            "sum",
        ),
        (
            "Seq I64",
            "sum(map(x ↦ x * 2, filter(x ↦ x ≠ 1, xs)))",
            &large,
            "sum",
        ),
        ("Vec I64 n", "sum(xs * 2)", &large, "sum"),
        ("Vec I64 n", "product(xs * 2)", &factors, "product"),
    ] {
        let source = format!("main(xs: {element}) → I64 ← {body}\n");
        let program = Program::new(&source, &["cranelift", "llvm"]);
        let input = |items: &[i64]| match element {
            "Seq I64" => format!("[[{}]]", words(items, ", ")),
            _ => words(items, " "),
        };
        for target in &program.targets {
            let context = format!("{} {body}", target.name);
            let error = program.on(target, &input(items)).expect_err(&context);
            assert!(
                !error.contains(&format!("{name} overflow")),
                "{context}: {error}"
            );
            // Without the item that fails, the total stops.
            let fine: Vec<_> = items.iter().copied().filter(|&x| x != MAX).collect();
            let error = program.on(target, &input(&fine)).expect_err(&context);
            assert!(
                error.contains(&format!("{name} overflow")),
                "{context}: {error}"
            );
        }
    }
}

/// The formula is only for the plain numbers of a range.
#[test]
fn calculated_ranges_keep_failures_and_effects() {
    for (name, item) in [
        ("sum", "quotient(9223372036854775807, 5 - x)"),
        ("product", "quotient(9223372036854775807, 5 - x)"),
    ] {
        let source = format!("main(a: Int, b: Int) → Int ← {name}(map(x ↦ {item}, a..=b))\n");
        let program = Program::new(&source, &["cranelift", "llvm"]);
        for target in &program.targets {
            let error = program.on(target, "[1, 10]").expect_err(target.name);
            assert!(
                error.contains("division by zero"),
                "{} {name}: {error}",
                target.name
            );
        }
    }
    // This has the form of a range, but its items can be too large.
    for name in ["sum", "product"] {
        let source = format!("main(a: Int, n: Int) → Int ← {name}(map(x ↦ a + x, 0..<n))\n");
        let program = Program::new(&source, &["cranelift", "llvm"]);
        for target in &program.targets[1..] {
            let plain = format!("main(a: Int, n: Int) → Int ← a + n\n");
            let plain = Program::new(&plain, &[target.name]);
            let item = plain.on(&plain.targets[1], &format!("[{MAX}, 1]"));
            assert_eq!(program.on(target, &format!("[{MAX}, 3]")), item, "{name}");
            assert_eq!(program.on(target, "[-3, 7]").is_ok(), true, "{name}");
        }
    }
    let source = "use std.io (printOrFail as print)\n\nshow(x) ←\n  _ ← print(f\"{x}\")\n  x\n\nmain(a: Int, b: Int)\n  → Int\n  effects\n    io.stdout\n  ← sum(map(show, a..=b))\n";
    let program = Program::new(source, &["cranelift", "llvm"]);
    for target in &program.targets {
        let output = program.printed(target, "[1, 3]");
        let printed = String::from_utf8(output.stdout).unwrap();
        assert_eq!(printed, "1\n2\n3\n⟨result: 6⟩\n", "{}", target.name);
    }
}

/// Native code leaves out the list only if nothing else reads it.
#[test]
fn ranges_are_added_up_wherever_they_are() {
    let source = "\
use std.seq (range)

triangle(n: Int) → Int ← sum(1..=n)

both(n: Int) → Int ←
  xs ← -2..<n
  sum(xs) * 1000 + length(xs)

twice(n: Int) → Int ←
  xs ← 1..=n
  sum(xs) + product(xs)

chosen(n: Int) → Int ← if n > 3 then sum(range(2, n)) else product(5..=n + 5)

nested(n: Int) → Int ← sum(map(k ↦ sum(k..=n) - product(0..<k), 1..=n))

limits(n: Int) → Int ← sum(1..=sum(1..=n))

main(ns: Seq Int) → Seq (Seq Int) ←
  map(n ↦ [triangle(n), both(n), twice(n), chosen(n), nested(n), limits(n)], ns)
";
    let program = Program::new(source, &["cranelift", "llvm"]);
    let range = |a: i64, b: i64| (a..b).collect::<Vec<_>>();
    let add = |a, b| sum(&range(a, b)).unwrap();
    let times = |a, b| product(&range(a, b)).unwrap();
    let expected: Vec<Vec<i64>> = (-3..9)
        .map(|n| {
            let nested = (1..=n).map(|k| add(k, n + 1) - times(0, k)).sum();
            let chosen = if n > 3 { add(2, n) } else { times(5, n + 6) };
            vec![
                add(1, n + 1),
                add(-2, n) * 1000 + (n + 2).max(0),
                add(1, n + 1) + times(1, n + 1),
                chosen,
                nested,
                add(1, add(1, n + 1) + 1),
            ]
        })
        .collect();
    for target in &program.targets {
        let found = program.on(target, "[[-3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 8]]");
        assert_eq!(
            found,
            Ok(format!("⟨result: {expected:?}⟩")),
            "{}",
            target.name
        );
    }
}

/// Lists from other lists, without arithmetic on the items.
fn random_list(below: &mut impl FnMut(u64) -> u64, depth: u32) -> String {
    if depth == 0 {
        return ["xs", "ys"][below(2) as usize].into();
    }
    let part = |below: &mut _| random_list(below, depth - 1);
    match below(9) {
        0 => format!("append({}, {})", part(below), part(below)),
        1 => format!("reverse({})", part(below)),
        2 => format!("filter(x ↦ x > {}, {})", below(4) as i64 - 2, part(below)),
        3 => format!("filter(x ↦ x ≠ 0, {})", part(below)),
        4 => format!("map(x ↦ if x > k then x else k, {})", part(below)),
        5 => format!("map(x ↦ if x = k then 1 else x, {})", part(below)),
        6 => format!("sort({})", part(below)),
        7 => format!("(if k > 0 then {} else {})", part(below), part(below)),
        _ => format!("[k, ..{}, -1]", part(below)),
    }
}

/// `run` has Ints of any size, so it says what the total is. Native code has to
/// give the same if that fits in 64 bits, however large it was on the way.
#[test]
fn random_totals_stop_only_if_the_result_does_not_fit() {
    let mut state = 7_u64;
    let mut below = |n: u64| {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) % n
    };
    let edges = [
        MAX,
        MIN,
        MAX - 1,
        MIN + 1,
        1 << 62,
        -1 << 62,
        1 << 32,
        1 << 31,
    ];
    let (mut fit, mut between, mut stop) = (0, 0, 0);
    for at in 0..20 {
        let name = ["sum", "product"][at % 2];
        let list = random_list(&mut below, 1 + at as u32 % 4);
        let header = "main(xs: Seq Int, ys: Seq Int, k: Int)";
        let header = format!("use std.seq (append)\n\n{header}");
        let source = format!("{header} → Int ← {name}({list})\n");
        let program = Program::new(&source, &["cranelift", "llvm"]);
        let all = format!("{header} → Seq Int ← {list}\n");
        let all = Program::new(&all, &[]);
        for _ in 0..8 {
            let mut items = |count| {
                let item = |_| match below(5) {
                    0 | 1 => edges[below(8) as usize],
                    2 => below(4) as i64 - 1,
                    _ => [1, -1][below(2) as usize],
                };
                (0..count).map(item).collect::<Vec<_>>()
            };
            let (xs, ys) = (items(4), items(3));
            let k = items(1)[0];
            let input = format!("[[{}], [{}], {k}]", words(&xs, ", "), words(&ys, ", "));
            let items = all.on(&all.targets[0], &input).unwrap();
            let items = items
                .trim_start_matches("⟨result: [")
                .trim_end_matches("]⟩");
            let items: Vec<i64> = (items.split(", ").filter(|item| !item.is_empty()))
                .map(|item| item.parse().unwrap())
                .collect();
            let (expected, quick) = if name == "sum" {
                let quick = items.iter().try_fold(0, |a: i64, b| a.checked_add(*b));
                (sum(&items), quick)
            } else {
                let quick = items.iter().try_fold(1, |a: i64, b| a.checked_mul(*b));
                (product(&items), quick)
            };
            match expected {
                None => stop += 1,
                Some(_) if quick.is_none() => between += 1,
                Some(_) => fit += 1,
            }
            for target in &program.targets {
                let found = program.on(target, &input);
                let context = format!("{} {input}\n{source}{found:?}", target.name);
                match expected {
                    Some(total) => {
                        assert_eq!(found, Ok(format!("⟨result: {total}⟩")), "{context}");
                    }
                    None if target.binary.is_none() => assert!(found.is_ok(), "{context}"),
                    None => {
                        let error = found.expect_err(&context);
                        assert!(error.contains("64 bits"), "{context}");
                    }
                }
            }
        }
    }
    // Enough of each, or the test says little.
    assert!(
        fit > 40 && between > 5 && stop > 30,
        "{fit} {between} {stop}"
    );
}

/// Cells in nested brackets, as programs read and print them.
fn nested(cells: &[i64], shape: &[usize]) -> String {
    let Some((extent, rest)) = shape.split_first() else {
        return cells[0].to_string();
    };
    let rows = cells.chunks_exact(cells.len() / extent);
    let rows: Vec<_> = rows.map(|row| nested(row, rest)).collect();
    format!("[{}]", rows.join(", "))
}

/// The index of a cell along each axis.
fn indices(mut cell: usize, shape: &[usize]) -> Vec<usize> {
    let mut found = vec![0; shape.len()];
    for (index, extent) in found.iter_mut().zip(shape).rev() {
        (*index, cell) = (cell % extent, cell / extent);
    }
    found
}

/// `body` adds up all axes of `a` but `kept`, the axes of its result in order.
/// Checked against sums in 128 bits, in a program of arrays and in one that
/// also takes a text.
fn check_axes(shape: &[usize], kept: &[usize], body: &str, axis: bool) {
    let made: Vec<usize> = kept.iter().map(|&at| shape[at]).collect();
    let ty = |shape: &[usize]| match shape {
        [] => "I64".to_string(),
        [n] => format!("Vec I64 {n}"),
        shape => format!("Array I64 {shape:?}"),
    };
    let (from, to) = (ty(shape), ty(&made));
    let plain = format!("main(a: {from}) → {to} ← {body}\n");
    let plain = Program::new(&plain, &["cranelift", "llvm", "rust"]);
    let mixed = format!("main(a: {from}, s: String) → {to} ← {body}\n");
    let mixed = Program::new(&mixed, &["cranelift", "llvm"]);

    let edges = [MAX, MIN, MAX - 1, MIN + 1, 1 << 62, -1 << 62];
    let mut state = 7_u64;
    let mut below = |n: u64| {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) % n
    };
    // Results that fit though a step does not, and results that do not fit.
    let (mut between, mut stops, mut late) = (0, 0, 0);
    for round in 0..80 {
        // Every other time one large number, and small ones that lead over the
        // limit and back.
        let count = shape.iter().product();
        let cells: Vec<i64> = (0..count)
            .map(|at| match below(3 + round % 4 * 4) {
                _ if round % 2 == 1 && at == 0 => [MAX, MIN][below(2) as usize],
                _ if round % 2 == 1 => [1, -1][below(2) as usize],
                0 => edges[below(edges.len() as u64) as usize],
                _ => below(5) as i64 - 2,
            })
            .collect();
        let mut sums = vec![0_i128; made.iter().product()];
        let mut left = false;
        for (at, &cell) in cells.iter().enumerate() {
            let at = indices(at, shape);
            let to = kept.iter().fold(0, |to, &axis| to * shape[axis] + at[axis]);
            sums[to] += i128::from(cell);
            left |= i64::try_from(sums[to]).is_err();
        }
        let first = sums.iter().position(|&sum| i64::try_from(sum).is_err());
        let expected = match first {
            None => {
                let sums: Vec<_> = sums.iter().map(|&sum| sum as i64).collect();
                between += usize::from(left);
                Ok(format!("⟨result: {}⟩", nested(&sums, &made)))
            }
            Some(first) => {
                stops += 1;
                late += usize::from(first > 0);
                let place = match (axis, indices(first, &made).as_slice()) {
                    (false, _) => "einsum sum overflow".into(),
                    (true, [at]) => format!("axis sum overflow in result {at}"),
                    (true, at) => format!("axis sum overflow in result {at:?}"),
                };
                Err(place)
            }
        };
        let inputs = [
            (&plain, words(&cells, " ")),
            (&mixed, format!("[{},\"é\"]", nested(&cells, shape))),
        ];
        for (program, input) in inputs {
            for target in &program.targets {
                let found = program.on(target, &input);
                let context = format!("{} {body} {input}: {found:?}", target.name);
                match (&found, &expected) {
                    (Err(found), Err(words)) => assert!(found.ends_with(words), "{context}"),
                    _ => assert_eq!(found, expected, "{context}"),
                }
            }
        }
    }
    assert!(between > 2 && stops > 2, "{body}: {between} {stops}");
    assert!(made.is_empty() || late > 0, "{body}: {late}");
}

#[test]
fn sums_along_an_axis_of_a_matrix() {
    check_axes(&[3, 2], &[1], "a → sumAxis(0)", true);
    check_axes(&[2, 3], &[0], "a → sumAxis(1)", true);
}

#[test]
fn sums_along_an_axis_of_a_transposed_matrix() {
    check_axes(&[2, 3], &[0], "transpose(a) → sumAxis(0)", true);
    check_axes(&[3, 2], &[1], "transpose(a) → sumAxis(1)", true);
}

#[test]
fn sums_along_an_axis_of_three() {
    check_axes(&[3, 2, 2], &[1, 2], "a → sumAxis(0)", true);
    check_axes(&[2, 3, 2], &[0, 2], "a → sumAxis(1)", true);
    check_axes(&[2, 2, 3], &[0, 1], "a → sumAxis(2)", true);
}

#[test]
fn sums_of_one_operand_of_einsum() {
    check_axes(&[3, 2], &[1], "einsum[ij→j](a)", false);
    check_axes(&[2, 3], &[], "einsum[ij→](a)", false);
    check_axes(&[2, 2, 3], &[1], "einsum[ijk→j](a)", false);
    check_axes(&[2, 3, 2], &[2, 0], "einsum[ijk→ki](a)", false);
}

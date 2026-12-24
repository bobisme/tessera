//! The order of tuples, and comparisons of arrays that give a mask, in packaged
//! native programs (bn-11b26).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, diagnostic, each};

fn compare(files: &Packaged, name: &str, source: &str, inputs: &[String]) -> Vec<String> {
    let cases: Vec<_> = inputs.iter().map(|input| ("", input.as_str())).collect();
    let runs = files.compare(&files.program(name, source), &cases);
    let failed = runs.iter().filter(|run| !run.status.success());
    failed
        .map(|run| diagnostic(run)["message"].as_str().unwrap().to_owned())
        .collect()
}

/// The first two parts that differ decide, however deep they are.
#[test]
fn tuples_are_ordered_by_their_first_difference() {
    let files = Packaged::new();
    let programs: &[(&str, &str, &[&str])] = &[
        (
            "numbers",
            "(Int, F64)",
            &["[1,0.5]", "[1,-0.0]", "[1,0.0]", "[2,-1.5]", "[-3,9.0]"],
        ),
        (
            "text_first",
            "(String, Int)",
            &[r#"["",0]"#, r#"["a",9]"#, r#"["ab",-1]"#, r#"["ab",0]"#],
        ),
        (
            "text_last",
            "(Rune, F32, String)",
            &[
                r#"["é",0.1,"b"]"#,
                r#"["é",0.1,"é"]"#,
                r#"["é",0.0,"z"]"#,
                r#"["🙂",0.1,""]"#,
            ],
        ),
        (
            "nested",
            "((String, Int), (I64, (String, String)), Int)",
            &[
                r#"[["a",1],[2,["x","y"]],3]"#,
                r#"[["a",1],[2,["x","y"]],4]"#,
                r#"[["a",1],[2,["x","yy"]],0]"#,
                r#"[["a",1],[2,["","z"]],9]"#,
                r#"[["a",1],[-2,["z","z"]],9]"#,
                r#"[["a",0],[5,["x","y"]],3]"#,
            ],
        ),
    ];
    each(programs, |(name, ty, values)| {
        let source = format!(
            "main(a, b) : {ty} × {ty} → (Bool, Bool, Bool, Bool) ← (a < b, a ≤ b, a > b, a ≥ b)\n"
        );
        let pairs = values
            .iter()
            .flat_map(|a| values.iter().map(move |b| format!("[{a},{b}]")));
        let failed = compare(&files, name, &source, &pairs.collect::<Vec<_>>());
        assert!(failed.is_empty(), "{name}: {failed:?}");
    });
}

/// Cells in row-major order, counting through `cells`.
fn array(cells: &[&str], shape: &[usize], next: &mut usize) -> String {
    let Some((&extent, inner)) = shape.split_first() else {
        *next += 1;
        return cells[(*next - 1) % cells.len()].into();
    };
    let items: Vec<_> = (0..extent).map(|_| array(cells, inner, next)).collect();
    format!("[{}]", items.join(","))
}

fn arrays(cells: &[&str], shapes: [&[usize]; 2]) -> String {
    let mut next = 0;
    let [a, b] = shapes.map(|shape| array(cells, shape, &mut next));
    format!("[{a},{b}]")
}

/// Every way to stretch an axis, with extents that the type fixes and with
/// extents that only the value knows. Shapes that do not fit are named.
#[test]
fn masks_stretch_axes_of_extent_one() {
    let files = Packaged::new();
    let elements: &[(&str, &[&str])] = &[
        ("Int", &["0", "-1", "7", "7", "2"]),
        ("F64", &["0.0", "-0.0", "1.5", "2.5"]),
        ("F32", &["0.1", "0.1", "-0.0"]),
        ("Rune", &["\"a\"", "\"é\"", "\"a\""]),
        ("Bool", &["true", "false", "true"]),
    ];
    each(elements, |(ty, cells)| {
        let ordered = !["Rune", "Bool"].contains(ty);
        let less = if ordered { "a < b" } else { "equalEach(b, a)" };
        let source = format!(
            "\
main(a, b) : Array {ty} [_,_,_] × Matrix {ty} _ _ → (Array Bool [_,_,_], Array Bool [_,_,_]) ← (equalEach(a, b), {less})
"
        );
        let shapes: &[[&[usize]; 2]] = &[
            [&[2, 2, 3], &[2, 3]],
            [&[2, 1, 3], &[2, 3]],
            [&[2, 2, 3], &[1, 3]],
            [&[2, 2, 1], &[2, 3]],
            [&[1, 2, 1], &[1, 3]],
            [&[2, 2, 0], &[2, 1]],
            [&[2, 2, 1], &[1, 0]],
            [&[2, 2, 3], &[2, 2]],
            [&[2, 3, 2], &[2, 2]],
            [&[1, 2, 0], &[2, 2]],
        ];
        let inputs: Vec<_> = shapes.iter().map(|&pair| arrays(cells, pair)).collect();
        assert_eq!(
            compare(&files, &format!("{ty}_known_late"), &source, &inputs),
            [
                "cannot broadcast shapes [2, 2, 3] and [2, 2]",
                "cannot broadcast shapes [2, 3, 2] and [2, 2]",
                "cannot broadcast shapes [1, 2, 0] and [2, 2]",
            ]
        );
        let test = if ordered { "≥" } else { "" };
        let part = |a: &str, b: &str| match test {
            "" => format!("equalEach({a}, {b})"),
            test => format!("{a} {test} {b}"),
        };
        let source = format!(
            "\
main(m, r, c, x) : Matrix {ty} 2 3 × Vec {ty} 3 × Matrix {ty} 2 1 × {ty} → (Matrix Bool 2 3, Matrix Bool 2 3, Matrix Bool 2 3, Matrix Bool 2 3, Vec Bool 3, Matrix Bool 2 3) ←
  ({}, {}, {}, {}, {}, {})
",
            part("m", "r"),
            part("c", "m"),
            part("c", "r"),
            part("x", "m"),
            part("r", "x"),
            part("m", "m"),
        );
        let mut next = 0;
        let mut inputs = Vec::new();
        for _ in 0..3 {
            let parts =
                [&[2, 3][..], &[3], &[2, 1], &[]].map(|shape| array(cells, shape, &mut next));
            inputs.push(format!("[{}]", parts.join(",")));
        }
        let failed = compare(&files, &format!("{ty}_known_early"), &source, &inputs);
        assert!(failed.is_empty(), "{ty}: {failed:?}");
    });
}

/// Two shapes of rank eight fill every lane of a failure.
#[test]
fn a_failure_names_both_shapes_of_rank_eight() {
    let files = Packaged::new();
    let source = "\
main(a, b) : Array Int [_,_,_,_,_,_,_,_] × Array Int [_,_,_,_,_,_,_,_] → Array Bool [_,_,_,_,_,_,_,_] ← equalEach(a, b)
";
    let ones = [1; 8];
    let mut last = ones;
    last[7] = 2;
    let mut other = ones;
    other[7] = 3;
    let shapes: [[&[usize]; 2]; 2] = [[&last, &ones], [&last, &other]];
    let inputs = shapes.map(|pair| arrays(&["1", "2"], pair));
    assert_eq!(
        compare(&files, "eight", source, &inputs),
        ["cannot broadcast shapes [1, 1, 1, 1, 1, 1, 1, 2] and [1, 1, 1, 1, 1, 1, 1, 3]"]
    );
}

/// Two small arrays can give a mask beyond the element limit.
#[test]
fn the_limit_counts_the_cells_of_the_mask() {
    let files = Packaged::new();
    let source = "\
count(m: Matrix Bool _ _) → Int ← length(m)
main(a, b) : Matrix Int _ 1 × Vec Int _ → Int ← count(equalEach(a, b))
";
    let inputs: Vec<_> = [(3, 4), (4097, 4096), (1, 0)]
        .iter()
        .map(|&(rows, columns)| arrays(&["1"], [&[rows, 1], &[columns]]))
        .collect();
    let failed = compare(&files, "limit", source, &inputs);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(failed[0].contains("element"), "{failed:?}");
}

/// A comparison of arrays can fail, so a callback that contains one is not
/// replaced by the values it chooses. Declared types would add steps to the helper
/// that prevent this anyway.
#[test]
fn a_mask_in_a_callback_keeps_its_failure() {
    let files = Packaged::new();
    let source = "\
use std.seq (flatMap)
pick(n, a, b, s, t) ←
  m ← a < b
  if n == 0 then s else t
main(a, b, s, t) : Vec Int _ × Vec Int _ × Seq String × Seq String → Seq String ←
  flatMap(n ↦ pick(n, a, b, s, t), [0, 1])
";
    let inputs = [
        r#"[[1,2],[2,1],["x"],["y","z"]]"#.to_owned(),
        r#"[[1,2],[2,1,0],["x"],["y","z"]]"#.to_owned(),
    ];
    assert_eq!(
        compare(&files, "callback", source, &inputs),
        ["cannot broadcast shapes [2] and [3]"]
    );
}

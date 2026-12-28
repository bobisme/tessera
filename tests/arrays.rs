use std::{fmt::Write, fs, process::Command};
use tessera::types::describe;

include!("support/typed.rs");

const MM: &str = include_str!("../examples/matmul.tes");
const GRAM: &str = include_str!("../examples/gram.tes");
const RGB: &str = include_str!("../examples/channels.tes");
const BIAS: &str = include_str!("../examples/row-bias.tes");
const BATCH: &str = include_str!("../examples/batches.tes");
const PACK: &str = "f : Vec Int n → Matrix Int 3 _\nf(x) ← x → reshape [_,3] → transpose";
const SWAP: &str = "f : Array Int [2,3,2] → Matrix Int 4 3\nf(x) ← x → swapAxes 0 2 → swapAxes 1 2 → reshape [4,3]";
const BROADCAST: &str =
    "f : Array Int [2,1,2] × Matrix Int 3 1 → Array Int [2,3,2]\nf(x,y) ← x + y";
const DOT: &str = "f : Matrix Int m n → Matrix Int m m\nf(x) ← x @ (x → transpose)";
const SUM: &str = "f : Matrix Int m n → Vec Int m\nf(x) ← x → sumAxis 1";
const ZERO: &str = "f : Matrix Int 3 0 → Vec Int 3\nf(x) ← x → sumAxis 1";
const FLAT: &str = "f : Matrix Int m 3 → Vec Int _\nf(x) ← x → transpose → flatten";
const WINDOW: &str =
    "f : Matrix Int 3 4 → Matrix Int 2 3\nf(x) ← x → sliceAxis 1 1 3 → transpose → compact";
const UNPACK: &str = "f : Matrix Int b*c 2 → Array Int [b,c,2]\nf(x) ← x → reshape [b,_,2]";
const EXACT: &str =
    "f : Matrix Int n 2 × Vec Int b → Array Int [b,_,2]\nf(x,witness) ← x → reshape [b,_,2]";

#[test]
fn checked_product_and_exact_quotient_match_concrete_reshapes() {
    let unpack = parse_typed(UNPACK).unwrap();
    let exact = parse_typed(EXACT).unwrap();
    for b in 0..5 {
        for c in 0..7 {
            let concrete = parse_typed(&format!(
                "f : Matrix Int {} 2 → Array Int [{b},{c},2]\nf(x) ← x → reshape [{b},{c},2]",
                b * c
            ))
            .unwrap();
            let data = (1..=(b * c * 2)).collect::<Vec<i64>>();
            let expected = concrete.reference_dims(&data, "").unwrap();
            let dims = format!("b={b},c={c}");
            let result = unpack.run_dims(&data, &dims);
            assert_eq!(result, unpack.reference_dims(&data, &dims));
            if b == 0 {
                assert!(result.unwrap_err().contains("zero divisor"));
                assert!(unpack.run_dims(&data, &format!("b={b}")).is_err());
            } else {
                assert_eq!(result.unwrap(), expected);
                assert_eq!(unpack.run_dims(&data, &format!("b={b}")).unwrap(), expected);
            }
        }
        for n in 0..12 {
            let data = (1..=(n * 2 + b)).collect::<Vec<i64>>();
            let dims = format!("b={b},n={n}");
            let result = exact.run_dims(&data, &dims);
            assert_eq!(result, exact.reference_dims(&data, &dims));
            if b != 0 && n % b == 0 {
                let c = n / b;
                let concrete = parse_typed(&format!(
                    "f : Matrix Int {n} 2 → Array Int [{b},{c},2]\nf(x) ← x → reshape [{b},{c},2]"
                ))
                .unwrap();
                assert_eq!(
                    result.unwrap(),
                    concrete
                        .reference_dims(&data[..(n * 2) as usize], "")
                        .unwrap()
                );
            } else {
                assert!(result.is_err(), "{dims}");
            }
        }
    }
    for (dims, message) in [
        ("", "ambiguous shape"),
        ("b=2,c=2", "expected 8 elements"),
        ("b=3", "cannot satisfy dimension c"),
        ("b=0,c=16777217", "element limit"),
        ("b=1,b=2", "duplicate dimension"),
        ("b*c=2", "unknown dimension"),
    ] {
        assert!(
            unpack
                .run_dims(&[1, 2, 3, 4], dims)
                .unwrap_err()
                .contains(message),
            "{dims}"
        );
    }
    assert!(
        parse_typed("f : Vec Int n*n → Int\nf(x) ← sum x")
            .unwrap()
            .run_dims(&[1, 2, 3, 4], "")
            .unwrap_err()
            .contains("ambiguous shape")
    );
    let pack = parse_typed("f : Array Int [b,c,2] → Matrix Int c*b 2\nf(x) ← x → reshape [b*c,2]")
        .unwrap();
    assert_eq!(pack.run_dims(&[], "b=0,c=3").unwrap(), "⟨result: []⟩");
    assert!(
        pack.run_dims(&[], &format!("b={},c=2", usize::MAX))
            .is_err()
    );
    assert!(
        unpack
            .explain()
            .contains("reshape axis 1 = c; guard: 2*b ≠ 0")
    );
    assert!(exact.explain().contains("2*n divisible by 2*b"));
    assert!(pack.explain().contains("reshape 2*b*c = 2*b*c"));
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn lean() {
    let src = "verification/Arrays.lean";
    assert!(Command::new("lean").arg(src).status().unwrap().success());
    let dir = tempfile::tempdir().unwrap();
    let bad = dir.path().join("Bad.lean");
    let code = fs::read_to_string(src).unwrap();
    let mutant = code.replace("row j + a i t", "row j - a i t");
    assert_ne!(code, mutant);
    fs::write(&bad, mutant).unwrap();
    let out = Command::new("lean").arg(bad).output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("error:"));
}

fn check(src: &str, x: &[i64], dims: &str, value: &str) {
    let p = parse_typed(src).unwrap();
    let expected = format!("⟨result: {value}⟩");
    assert_eq!(p.run_dims(x, dims).unwrap(), expected);
    assert_eq!(p.reference_dims(x, dims).unwrap(), expected);
}

#[test]
fn views_and_axes() {
    let data = (1..=12).collect::<Vec<_>>();
    check(
        SWAP,
        &data,
        "",
        "[[1, 3, 5], [7, 9, 11], [2, 4, 6], [8, 10, 12]]",
    );
    check(
        PACK,
        &data,
        "",
        "[[1, 4, 7, 10], [2, 5, 8, 11], [3, 6, 9, 12]]",
    );
    check(FLAT, &data[..6], "", "[1, 4, 2, 5, 3, 6]");
    check(WINDOW, &data, "", "[[2, 6, 10], [3, 7, 11]]");
    for (output, body, value) in [
        ("Vec Int 2", "w → sumAxis 0", "[18, 21]"),
        ("Vec Int 2", "einsum[ij→j](w)", "[18, 21]"),
        (
            "Matrix Int 3 2",
            "w + (x → sliceAxis 0 1 2 → sliceAxis 1 1 3)",
            "[[8, 10], [12, 14], [16, 18]]",
        ),
        (
            "Matrix Int 3 3",
            "w @ (w → transpose)",
            "[[13, 33, 53], [33, 85, 137], [53, 137, 221]]",
        ),
        ("Matrix Int 3 0", "w → sliceAxis 1 2 2", "[]"),
        (
            "Vec Int 4",
            "w → sliceAxis 0 1 3 → flatten",
            "[6, 7, 10, 11]",
        ),
    ] {
        check(
            &format!("f : Matrix Int 3 4 → {output}\nf(x) ←\n  w ← x → sliceAxis 1 1 3\n  {body}"),
            &data,
            "",
            value,
        );
    }
    check(
        BIAS,
        &[1, 2, 3, 4, 5, 6, 10, 20, 30],
        "cols=3",
        "[[11, 22, 33], [14, 25, 36]]",
    );
    check(
        BROADCAST,
        &[1, 2, 3, 4, 10, 20, 30],
        "",
        "[[[11, 12], [21, 22], [31, 32]], [[13, 14], [23, 24], [33, 34]]]",
    );
    check(
        GRAM,
        &data[..6],
        "features=3",
        "[[17, 22, 27], [22, 29, 36], [27, 36, 45]]",
    );
    check(DOT, &data[..6], "m=2", "[[14, 32], [32, 77]]");
    check(
        BATCH,
        &data[..8],
        "batch=2,cols=2",
        "[[[10, 14], [14, 20]], [[74, 86], [86, 100]]]",
    );
    check(ZERO, &[], "", "[0, 0, 0]");
    check(MM, &[], "m=2,k=0,n=2", "[[0, 0], [0, 0]]");
    check(
        "f : Matrix Int n n → Int\nf(x) ← x → sumAxis 0 → sumAxis 0",
        &data[..4],
        "n=2",
        "10",
    );
    check(
        "f : Matrix Int 2 2 → Matrix Int 2 2\nf(x) ← (x - (x → transpose))²",
        &[1, 3, 5, 2],
        "",
        "[[0, 4], [4, 0]]",
    );
    assert_eq!(
        parse_typed(RGB).unwrap().run_dims(&data, "w=2").unwrap(),
        "⟨totals: [22, 26, 30], brightness: [[6, 15], [24, 33]]⟩"
    );
    assert!(
        describe(&typed(GRAM))
            .unwrap()
            .contains("Matrix Int features features")
    );
}

#[test]
fn output_views_keep_backing_after_program_and_input_drop() {
    let outputs = {
        let program = parse_typed(
            "f : Vec Int n → ⟨slice: Vec Int 2 ∥ copy: Vec Int 2 ∥ other: Vec Int 2⟩
pack : Vec Int 2 → Vec Int 2
pack(x) ← x → compact
f(x) ←
  window ← x → sliceAxis 0 2 4
  ⟨slice: window ∥ copy: pack(window) ∥ other: pack(window)⟩",
        )
        .unwrap();
        program.int_output_views(&[1, 2, 3, 4, 5, 6], "").unwrap()
    };
    let [slice, copy, other] = outputs.as_slice() else {
        panic!("expected three output fields");
    };
    assert_eq!((&*slice.name, &*copy.name), ("slice", "copy"));
    assert_eq!(slice.view.base_offset(), 2);
    assert_eq!(slice.view.backing().len(), 6);
    assert_eq!(slice.view.as_slice(), Some([3, 4].as_slice()));
    assert!(!copy.view.shares_storage(&slice.view));
    assert!(!copy.view.shares_storage(&other.view));
    assert_eq!(copy.view.backing(), [3, 4]);
}

#[test]
fn rectangular_products() {
    let p = parse_typed(MM).unwrap();
    for m in [1, 2, 3, 4, 5, 8] {
        for k in 1..=6 {
            for n in [1, 2, 3, 4, 5, 6, 7, 15, 16, 17, 32, 48] {
                let x = (0..m * k + k * n)
                    .map(|i| (i * 17 % 23) as i64 - 11)
                    .collect::<Vec<_>>();
                let expected = (0..m)
                    .map(|i| {
                        (0..n)
                            .map(|j| {
                                (0..k)
                                    .map(|h| x[i * k + h] * x[m * k + h * n + j])
                                    .sum::<i64>()
                            })
                            .collect::<Vec<_>>()
                    })
                    .collect::<Vec<_>>();
                let dims = format!("m={m},n={n}");
                assert_eq!(
                    p.run_dims(&x, &dims).unwrap(),
                    format!("⟨result: {expected:?}⟩")
                );
                assert_eq!(p.reference_dims(&x, &dims), p.run_dims(&x, &dims));
            }
        }
    }
}

#[test]
fn signed_tile_boundaries() {
    let p = parse_typed(MM).unwrap();
    for x in [
        i32::MIN as i64 - 1,
        i32::MIN as i64,
        -123,
        i32::MAX as i64,
        1 << 32,
        i64::MAX,
    ] {
        let mut data = vec![x; 4];
        data.extend((0..16).map(|i| i % 3 - 1));
        let dims = "m=4,k=1,n=16";
        let expected = p.reference_dims(&data, dims).unwrap();
        assert_eq!(p.run_dims(&data, dims).unwrap(), expected);
    }
}

#[test]
fn reject() {
    for (sig, body, why) in [
        (
            "Matrix Int m n → Matrix Int m n",
            "x → transpose",
            "inferred",
        ),
        (
            "Matrix Int 2 3 → Matrix Int 2 3",
            "x @ x",
            "inner dimensions",
        ),
        (
            "Matrix Int m n → Vec Int n",
            "x → sumAxis 2",
            "outside rank",
        ),
        (
            "Matrix Int 2 3 → Matrix Int 2 3",
            "x + (x → transpose)",
            "broadcast",
        ),
        (
            "Matrix Int 2 3 → Matrix Int 2 2",
            "x → reshape [2,2]",
            "element count",
        ),
        (
            "Matrix Int 2 3 → Matrix Int 2 2",
            "x → reshape [_,_]",
            "only one",
        ),
        (
            "Matrix Int m n → Matrix Int n m",
            "x → reshape [n,o]",
            "unknown reshape",
        ),
        ("Matrix Int 20000000 0 → Int", "sum x", "element limit"),
        ("Matrix Int m n → Int", "x → sort → sum", "unsupported"),
    ] {
        let err = describe(&format!("f : {sig}\nf(x) ← {body}")).unwrap_err();
        assert!(err.contains(why), "{err}");
    }
    let mm = parse_typed(MM).unwrap();
    for dims in ["", "m=1,m=1", "m=1,j=1", "m=1,k=2,n=1", "m=0,n=0", "k=-2"] {
        assert!(mm.run_dims(&[1, 2], dims).is_err(), "{dims}");
    }
    assert!(
        parse_typed(RGB)
            .unwrap()
            .run_dims(&[256, 0, 0], "w=1")
            .is_err()
    );
    assert!(parse_typed(PACK).unwrap().run(&[1; 4]).is_err());
    check(MM, &[i64::MAX, 2], "m=1,n=1", "[[18446744073709551614]]");
    // Only a partial sum needs more than 64 bits.
    check(
        MM,
        &[i64::MAX, 1, -1, 1, 1, 1],
        "m=1,n=1",
        "[[9223372036854775807]]",
    );
    let sized = parse_typed(&MM.replace("Int", "I64")).unwrap();
    assert!(sized.run_dims(&[i64::MAX, 2], "m=1,n=1").is_err());
    check(
        MM,
        &[i64::MAX, -1, 1, 1],
        "m=1,n=1",
        "[[9223372036854775806]]",
    );
    let sized = SUM.replace("Int", "I64");
    check(&sized, &[i64::MAX, 1, -1], "m=1", "[9223372036854775807]");
    let sized = parse_typed(&sized).unwrap();
    assert!(sized.run_dims(&[i64::MAX, 1, 0], "m=1").is_err());
}

#[test]
fn standalone() {
    let dir = tempfile::tempdir().unwrap();
    let mut main = String::new();
    for (i, (src, dims, n)) in [
        (MM, "m=2,n=2", 12),
        (GRAM, "rows=2", 6),
        (RGB, "h=2", 12),
        (BIAS, "cols=3", 9),
        (BATCH, "cols=2,batch=2", 8),
        (PACK, "", 12),
        (SWAP, "", 12),
        (BROADCAST, "", 7),
        (DOT, "m=2", 6),
        (SUM, "m=1", 3),
        (ZERO, "", 0),
        (FLAT, "", 6),
        (WINDOW, "", 12),
        (UNPACK, "b=2", 12),
        (UNPACK, "b=0,c=3", 0),
        (UNPACK, "b=2,c=16777217", 0),
        (EXACT, "b=2", 14),
    ]
    .iter()
    .enumerate()
    {
        let p = parse_typed(src).unwrap();
        let mut code = p.rust().unwrap();
        writeln!(code, "#[test] fn case_{i}(){{").unwrap();
        for xs in [
            (1..=*n).collect::<Vec<i64>>(),
            vec![0; *n as usize + 1],
            vec![i64::MAX; *n as usize],
            vec![i64::MIN; *n as usize],
            vec![],
        ] {
            // A build stops where an I64 does.
            // One with bounds takes no input that overflows.
            let words = parse_typed(&src.replace("Int", "I64"));
            let expected = words.as_ref().unwrap_or(&p).reference_dims(&xs, dims).ok();
            if let Some(expected) = &expected {
                assert_eq!(p.reference_dims(&xs, dims).as_ref(), Ok(expected));
            }
            writeln!(
                code,
                "assert_eq!(kernel_dims(&{xs:?},{dims:?}).ok().as_deref(),{expected:?});"
            )
            .unwrap();
        }
        code.push('}');
        fs::write(dir.path().join(format!("m{i}.rs")), code).unwrap();
        writeln!(main, "mod m{i};").unwrap();
    }
    fs::write(dir.path().join("all.rs"), main).unwrap();
    assert!(
        Command::new("rustc")
            .current_dir(dir.path())
            .args(["--edition=2024", "-O", "--test", "all.rs"])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new(dir.path().join("all"))
            .status()
            .unwrap()
            .success()
    );
}

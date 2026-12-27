//! `map` and `mapRows` over dense arrays in packaged Cranelift and LLVM
//! builds, compared with the interpreter under a checking allocator.
//!
//! The launcher runs the first item alone and later items in blocks. A block
//! that fails is rerun item by item, so many cases put failures in different
//! rows, steps and lanes and check which one is reported.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, call, diagnostic, each, limited, optimized, text};

const MAX: &str = "9223372036854775807";

type Input = (&'static str, &'static str);
type Case = (&'static str, &'static str, &'static [Input]);

const VECTORS: &[Case] = &[
    (
        "increment",
        "main(xs) : Vec Int n → Vec Int n ← map(x ↦ x + 1, xs)\n",
        &[
            ("", ""),
            ("n=0", ""),
            ("", "5"),
            ("n=3", "1 2 3"),
            ("n=2", "1 2 3"),
            ("", "1 2 9223372036854775807 9223372036854775807"),
            ("", "9223372036854775807"),
        ],
    ),
    (
        // Item 1 fails at the third step and item 2 at the first.
        "competing-steps",
        "main(xs) : Vec Int n → Vec Int n ← map(x ↦ (x * 4) + (x - 9000000000000000000), xs)\n",
        &[
            ("", "1 2 3 4"),
            ("", "1 -9000000000000000000 3000000000000000000 4"),
            ("", "1 3000000000000000000 -9000000000000000000 4"),
        ],
    ),
    (
        "magnitudes",
        "main(xs) : Vec Int n → Vec Int n ← map(x ↦ abs(x) + 1, xs)\n",
        &[
            ("", "3 -4 0"),
            ("", "1 -9223372036854775807 -9223372036854775808"),
        ],
    ),
    (
        "reals",
        "main(xs) : Vec F64 n → Vec F64 n ← map(x ↦ exp(x) / x, xs)\n",
        &[
            ("", "1 2 -0.5"),
            ("", "1 1000 0"),
            ("", "1 0 1000"),
            ("", "1 nan"),
        ],
    ),
    (
        "roots",
        "f(x) : Matrix F32 m n → Matrix F32 m n ← mapRows(r ↦ sqrt(r) / 2, x)\n",
        &[
            ("m=2,n=2", "1 2 -0.0 1e-45"),
            // Row 1 fails after a full row, at its second element.
            ("m=3,n=2", "1 2 3 -4 -5 6"),
            ("m=0,n=2", ""),
        ],
    ),
    (
        "singles",
        "main(xs) : Vec F32 n → Vec F32 n ← map(x ↦ x * 0.1 - 1, xs)\n",
        &[("", "1 2 3 1e38"), ("", "")],
    ),
    (
        "constant",
        "main(xs) : Vec Int n → Vec Int n ← map(x ↦ 7, xs)\n",
        &[("", "1 2 3"), ("", "")],
    ),
    (
        // The captured computation fails only if there are items.
        "captured-scalar",
        "f(x,k) : Vec Int m × Vec Int n → Vec Int m ← map(a ↦ a * sum(k * 2) + length(k), x)\n",
        &[
            ("m=3,n=2", "1 2 3 3 4"),
            ("m=2,n=2", "1 2 3 9223372036854775807"),
            ("m=0,n=2", "3 9223372036854775807"),
            ("m=2,n=0", "1 2"),
        ],
    ),
    (
        "captured-array",
        "f(x,k) : Vec Int m × Vec Int n → Matrix Int m n ← map(a ↦ k * a, x)\n",
        &[
            ("m=3,n=2", "1 2 3 4 5"),
            ("m=3,n=1", "1 2 3 4"),
            ("m=0,n=2", "4 5"),
            ("m=2,n=0", "4 5"),
            ("m=3,n=2", "1 2 3 4 4611686018427387904"),
        ],
    ),
    (
        "shared-row",
        "f(x,k) : Vec Int m × Vec Int n → Matrix Int m n ← map(x ↦ k, x)\n",
        &[("m=3,n=2", "1 2 3 4 5"), ("m=0,n=2", "4 5")],
    ),
];

const ROWS: &[Case] = &[
    (
        "two-closures",
        include_str!("fixtures/native-coverage/map-rows.tes"),
        &[
            ("", "1 2 3 4 5 6 10 20"),
            ("", "10 20"),
            ("", "1 2 3 4 5 9223372036854775807 10 20"),
            // Only the second closure overflows.
            ("", "1 2 3 4 5 6 10 9223372036854775800"),
        ],
    ),
    (
        "steps",
        "f(x,k) : Matrix Int m n × Vec Int n → Matrix Int m n ← mapRows(r ↦ (r * 2 + k) - sum(r), x)\n",
        &[
            ("m=3,n=2", "1 2 3 4 5 6 7 8"),
            ("m=1,n=1", "1 2"),
            ("m=0,n=2", "7 8"),
            ("m=2,n=0", ""),
            // Row 1 fails at `+`, row 2 at `*`.
            (
                "m=3,n=2",
                "1 2 3 4 5 9223372036854775807 7 9223372036854775800",
            ),
            (
                "m=3,n=2",
                "1 2 3 4 5 4611686018427387904 7 9223372036854775000",
            ),
        ],
    ),
    (
        "row-sums",
        "f(x) : Matrix Int m n → Vec Int m ← mapRows(r ↦ r → abs → sum, x)\n",
        &[
            ("m=3,n=2", "1 -2 3 -4 5 6"),
            ("m=2,n=0", ""),
            // Row 1 fails in the sum, row 2 in `abs`.
            (
                "m=3,n=2",
                "1 2 9223372036854775807 1 -9223372036854775808 1",
            ),
            (
                "m=3,n=2",
                "1 2 1 -9223372036854775808 9223372036854775807 1",
            ),
        ],
    ),
    (
        "normalized",
        "f(x) : Matrix F64 m n → Matrix F64 m n ← mapRows(r ↦ r / sum(r), x)\n",
        &[
            ("m=3,n=2", "1 2 3 4 0.1 0.2"),
            ("m=3,n=2", "1 2 1 -1 1e308 1e308"),
            ("m=3,n=2", "1 2 1e308 1e308 1 -1"),
            ("m=2,n=1", "-0.0 1"),
        ],
    ),
    (
        "negative-zeros",
        "f(x) : Matrix F64 m n → ⟨row: Matrix F64 m n ∥ sum: Vec F64 m⟩ ←
  ⟨row: mapRows(r ↦ r * 1, x) ∥ sum: mapRows(r ↦ sum(r), x)⟩
",
        &[("m=3,n=1", "-0.0 -0.0 -0.0")],
    ),
    (
        "single-rows",
        "f(x) : Matrix F32 m n → Matrix F32 m n ← mapRows(r ↦ r * 0.1 + sum(r), x)\n",
        &[("m=3,n=2", "1 2 3 4 5 6"), ("m=3,n=2", "1 2 3 4 3e38 3e38")],
    ),
    (
        // The body has no lifted form, so items always run one by one.
        "softmax",
        "f(x) : Matrix F64 m n → Matrix F64 m n ← mapRows(r ↦ (r → softmax 0) * 2, x)\n",
        &[("m=3,n=2", "1 2 3 4 5 9"), ("m=2,n=0", ""), ("m=0,n=2", "")],
    ),
    (
        "run-time-broadcast",
        "f(x,k) : Matrix Int m n × Vec Int j → Matrix Int m _ ← mapRows(r ↦ (r + 1) + k, x)\n",
        &[
            ("m=3,n=2,j=2", "1 2 3 4 5 6 7 8"),
            ("m=2,n=3,j=1", "1 2 3 4 5 6 7"),
            ("m=2,n=1,j=3", "1 2 3 4 5"),
            ("m=2,n=3,j=2", "1 2 3 4 5 6 7 8"),
            // The overflow comes before the shape conflict.
            ("m=2,n=3,j=2", "9223372036854775807 2 3 4 5 6 7 8"),
            // The conflict in row 0 comes before the overflow in row 1.
            ("m=2,n=3,j=2", "1 2 3 9223372036854775807 5 6 7 8"),
            ("m=0,n=3,j=2", "7 8"),
        ],
    ),
    (
        "guarded-call",
        "g(r) : Vec Int 3 → Vec Int 3 ← r + 1
f(x) : Matrix Int m n → Matrix Int m _ ← mapRows(r ↦ g(r * 2), x)
",
        &[
            ("m=2,n=3", "1 2 3 4 5 6"),
            ("m=2,n=2", "1 2 3 4"),
            ("m=2,n=2", "1 9223372036854775807 3 4"),
            // No item runs, so the guard does not either.
            ("m=0,n=2", ""),
        ],
    ),
    (
        "bad-slice",
        "g(r) : Vec Int n → Vec Int 2 ← r → sliceAxis 0 1 3
f(x) : Matrix Int m n → Matrix Int m 2 ← mapRows(g, x)
",
        &[
            ("m=3,n=3", "1 2 3 4 5 6 7 8 9"),
            ("m=2,n=2", "1 2 3 4"),
            ("m=0,n=2", ""),
        ],
    ),
    (
        "views",
        "g(r) ← r → reshape [2,2] → transpose → sumAxis 0
f(x) : Matrix Int m 4 → Matrix Int m 2 ← mapRows(g, x)
",
        &[
            ("", "1 2 3 4 5 6 7 8 9 10 11 12"),
            ("", "1 2 3 4 5 6 9223372036854775807 9223372036854775807"),
            ("m=0", ""),
        ],
    ),
    (
        "squares",
        "g(r) ← (r → reshape [2,2]) @ (r → reshape [2,2]) → flatten
f(x) : Matrix Int m 4 → Matrix Int m 4 ← mapRows(g, x)
",
        &[
            ("", "1 2 3 4 5 6 7 8 9 10 11 12"),
            ("", "1 2 3 4 5 6 7 8 3037000500 0 0 3037000500"),
        ],
    ),
    (
        "later-stages",
        "f(x) : Matrix Int m n → ⟨a: Matrix Int m n ∥ t: Vec Int m ∥ s: Int⟩ ←
  y ← mapRows(r ↦ r * 2, x)
  t ← mapRows(r ↦ sum(r), y) + 1
  ⟨a: y ∥ t: t ∥ s: sum(t)⟩
",
        &[
            ("m=3,n=2", "1 2 3 4 5 6"),
            ("m=0,n=2", ""),
            ("m=2,n=1", "1 4611686018427387903"),
        ],
    ),
    (
        "bad-dims",
        "f(x) : Matrix Int m n → Matrix Int m n ← mapRows(r ↦ r + 1, x)\n",
        &[
            ("m=2,n=2", "1 2 3"),
            ("m=1,n=2", "1 2"),
            ("m=2", "1 2 3"),
            ("", "1 2"),
            ("k=1", "1"),
        ],
    ),
];

const NESTED: &[Case] = &[
    (
        "row-of-items",
        "f(x,w) : Matrix Int m n × Vec Int n → Matrix Int m n ← mapRows(r ↦ map(y ↦ y * 2 + sum(r), r) + w, x)\n",
        &[
            ("m=3,n=2", "1 2 3 4 5 6 10 20"),
            ("m=3,n=1", "1 2 3 4"),
            ("m=0,n=2", "10 20"),
            ("m=2,n=0", ""),
            ("m=3,n=2", "1 2 3 4 5 9223372036854775807 10 20"),
            // Row 1 fails at the later `+ w`, row 2 inside the inner map.
            (
                "m=3,n=2",
                "1 2 8 9 4611686018427387904 1 9223372036854775790 1",
            ),
        ],
    ),
    (
        "table",
        "f(x,w) : Vec Int m × Vec Int n → Matrix Int m n ← map(a ↦ map(b ↦ a * b + 1, w), x)\n",
        &[
            ("m=3,n=2", "1 2 3 4 5"),
            ("m=0,n=2", "4 5"),
            ("m=3,n=0", "1 2 3"),
            ("m=3,n=2", "1 2 3 4 4611686018427387904"),
        ],
    ),
    (
        "differences",
        "f(x) : Matrix F64 m n → Array F64 [m,n,n] ← mapRows(r ↦ map(a ↦ r - a, r), x)\n",
        &[
            ("m=3,n=2", "1 2 3 4 5 6"),
            ("m=2,n=0", ""),
            ("m=3,n=2", "1 2 3 4 1e308 -1e308"),
        ],
    ),
    (
        // The inner map ignores its item but not the row.
        "repeated-row",
        "f(x) : Matrix Int m n → Array Int [m,n,n] ← mapRows(r ↦ map(a ↦ r * 2, r), x)\n",
        &[
            ("m=3,n=2", "1 2 3 4 5 6"),
            ("m=2,n=2", "1 2 3 9223372036854775807"),
        ],
    ),
    (
        "maps-of-maps",
        "f(x) : Matrix F64 m n → Matrix F64 n m ← mapRows(r ↦ exp(r), mapRows(r ↦ r / 2, x)) → transpose\n",
        &[("m=3,n=2", "1 2 3 4 5 6"), ("m=3,n=2", "1 2 3 4 5 6000")],
    ),
    (
        "three-levels",
        "g(x,r) ← map(a ↦ sum(mapRows(q ↦ sum(q) * a, x)), r)
f(x) : Matrix Int m n → Matrix Int m n ← mapRows(r ↦ g(x,r), x)
",
        &[
            ("m=3,n=2", "1 2 3 4 5 6"),
            ("m=0,n=2", ""),
            ("m=2,n=2", "1 2 3 4611686018427387904"),
        ],
    ),
];

fn verify(programs: &[Case]) {
    let packaged = Packaged::new();
    each(programs, |(name, source, cases)| {
        let outcomes = packaged.compare(&packaged.program(name, source), cases);
        assert!(outcomes.iter().any(|run| run.status.success()), "{name}");
    });
}

#[test]
fn maps_over_vectors_match() {
    verify(VECTORS);
}

#[test]
fn maps_over_rows_match() {
    verify(ROWS);
}

#[test]
fn nested_maps_match() {
    verify(NESTED);
}

fn numbers(values: impl Iterator<Item = i64>) -> String {
    values.map(|x| x.to_string()).collect::<Vec<_>>().join(" ")
}

/// Long enough for several blocks, with failures inside and between them.
#[test]
fn failures_in_later_blocks_match() {
    let packaged = Packaged::new();
    let source =
        "f(x,k) : Matrix I64 m n × Vec I64 n → Vec I64 m ← mapRows(r ↦ sum(r * 2 + k), x)\n";
    let (rows, columns) = (6000, 5);
    let cells = |failures: &[(usize, i64)]| {
        let mut cells: Vec<i64> = (0..(rows + 1) * columns).map(|i| i as i64 % 91).collect();
        for &(at, value) in failures {
            cells[at] = value;
        }
        numbers(cells.into_iter())
    };
    // Doubling fails for the first value. Only the sum fails for a row of
    // the second, which needs two of them.
    let (double, half) = (i64::MAX, i64::MAX / 2 - 100);
    let inputs = [
        cells(&[]),
        cells(&[(4 * columns + 2, double)]),
        cells(&[(29_999, double)]),
        cells(&[(20_000, half), (20_001, half), (20_006, double)]),
        cells(&[(20_000, double), (25_001, half), (25_002, half)]),
        cells(&[(9_003, half), (9_004, half), (9_008, half), (9_009, half)]),
    ];
    let dims = format!("m={rows},n={columns}");
    let inputs: Vec<_> = inputs
        .iter()
        .map(|cells| (dims.as_str(), cells.as_str()))
        .collect();
    let outcomes = packaged.compare(&packaged.program("blocks", source), &inputs);
    let operations: Vec<_> = outcomes[1..]
        .iter()
        .map(|run| diagnostic(run)["operation"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        operations,
        ["multiply", "multiply", "sum", "multiply", "sum"]
    );
}

/// Buffers belong to a map, not to its items.
#[test]
fn allocations_do_not_grow_with_the_items() {
    let packaged = Packaged::new();
    // Blocks of rows, rows one by one, and one map inside another.
    let programs = [
        "f(x) : Matrix F64 m n → Matrix F64 m n ← mapRows(r ↦ r * 2 + sum(r), x)\n",
        "f(x) : Matrix F64 m n → Matrix F64 m n ← mapRows(r ↦ (r → softmax 0) * 2, x)\n",
        "f(x) : Matrix F64 m n → Matrix F64 m n ← mapRows(r ↦ map(a ↦ a * 2, r → softmax 0), x)\n",
    ];
    for (index, source) in programs.into_iter().enumerate() {
        let name = format!("allocations-{index}");
        let program = packaged.program(&name, source);
        let (built, binary) = packaged.build(&program, optimized());
        assert!(built.status.success(), "{built:?}");
        let count = |rows: i64| {
            let mut command = limited(&binary);
            command.args(["--dims", &format!("m={rows},n=4")]);
            command.env("TESSERA_NATIVE_ARRAY_STATS", "1");
            let run = call(&mut command, &numbers((0..rows * 4).map(|x| x % 7)));
            assert!(run.status.success(), "{run:?}");
            let stats = text(&run.stderr).split_once("allocations=").unwrap().1;
            let (count, _) = stats.split_once(' ').unwrap();
            count.parse::<usize>().unwrap()
        };
        let (few, many) = (count(8), count(9_000));
        assert!((1..=few + 2).contains(&many), "{source}: {few} then {many}");
    }
}

/// A block whose stages disagree about shapes would only be slow, because its
/// items then run one by one. So check that the fast form is really used.
#[test]
fn lifted_bodies_finish_their_blocks() {
    let packaged = Packaged::new();
    let programs = [
        (
            "scalar",
            "Vec F64 m",
            "map(a ↦ exp(sqrt(abs(a)) / 9) * 2 + 1, x → sumAxis 1)",
        ),
        (
            "captures",
            "Matrix F64 m 4",
            "mapRows(r ↦ (r - k) * sum(k) + length(r), x)",
        ),
        (
            "reductions",
            "Matrix F64 m 4",
            "mapRows(r ↦ r / (sum(r) + 1), x)",
        ),
        (
            "nested",
            "Matrix F64 m 4",
            "mapRows(r ↦ map(a ↦ a * sum(r) + sum(k), r) + k, x)",
        ),
        (
            "table",
            "Array F64 [m,4,4]",
            "mapRows(r ↦ map(a ↦ r - a, r), x)",
        ),
        ("views", "Matrix F64 m 2", "mapRows(g, x)"),
        (
            "whole-sum",
            "Vec F64 m",
            "mapRows(r ↦ sum(map(a ↦ r - a, r)), x)",
        ),
        ("item", "Matrix F64 m 4", "mapRows(r ↦ r, x)"),
        ("capture", "Matrix F64 m 4", "mapRows(r ↦ k, x)"),
    ];
    let views = "g(r) ← (r → reshape [2,2]) @ (r → reshape [2,2]) → transpose → sliceAxis 0 0 1 → flatten\n";
    each(&programs, |(name, result, body)| {
        let source = format!("{views}f(x,k) : Matrix F64 m 4 × Vec F64 4 → {result} ← {body}\n");
        let program = packaged.program(name, &source);
        let (built, binary) = packaged.build(&program, optimized());
        assert!(built.status.success(), "{built:?}");
        let mut command = limited(&binary);
        command.env("TESSERA_NATIVE_ARRAY_STATS", "1");
        let run = call(&mut command, &numbers((0..404).map(|x| x % 7)));
        let stats = text(&run.stderr);
        assert!(run.status.success(), "{name}: {run:?}");
        assert!(
            stats.contains("native-array-maps blocks="),
            "{name}: {stats}"
        );
        assert!(!stats.contains("blocks=0 "), "{name}: {stats}");
        assert!(stats.contains(" reruns=0\n"), "{name}: {stats}");
    });
}

/// How deep a generated body nests.
const DEPTH: usize = 3;

/// A small generator of well-typed bodies. Every choice comes from the seed.
struct Draw {
    state: u64,
    int: bool,
    /// A value whose double is not finite.
    huge: &'static str,
}

impl Draw {
    fn below(&mut self, limit: usize) -> usize {
        // SplitMix64.
        self.state = self.state.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        ((z ^ (z >> 31)) % limit as u64) as usize
    }

    /// Pick a leaf at depth zero, and never one at the root.
    fn choice(&mut self, depth: usize, leaves: usize, all: usize) -> usize {
        match depth {
            0 => self.below(leaves),
            DEPTH => leaves + self.below(all - leaves),
            _ => self.below(all),
        }
    }

    fn operator(&mut self) -> &'static str {
        ["+", "-", "*", "/"][self.below(if self.int { 3 } else { 4 })]
    }

    /// A vector over the row `r`, or `item` over an item of it.
    fn vector(&mut self, depth: usize) -> String {
        match self.choice(depth, 2, 8) {
            0 => "r".into(),
            1 => "k".into(),
            2..=4 => {
                let (left, right) = (self.vector(depth - 1), self.vector(depth - 1));
                format!("({left} {} {right})", self.operator())
            }
            5 => {
                let (left, right) = (self.vector(depth - 1), self.scalar(depth - 1, &[]));
                format!("({left} {} {right})", self.operator())
            }
            6 => format!("abs({})", self.vector(depth - 1)),
            _ => {
                let source = self.vector(depth - 1);
                let body = self.scalar(depth - 1, &["a"]);
                format!("map(a ↦ {body}, {source})")
            }
        }
    }

    fn scalar(&mut self, depth: usize, items: &[&str]) -> String {
        match self.choice(depth, 3, 6) {
            0 if !items.is_empty() => items[self.below(items.len())].into(),
            0 | 1 => ["2", "3", "7"][self.below(3)].into(),
            2 => ["sum(k)", "sum(r)", "length(r)"][self.below(3)].into(),
            3 => format!("sum({})", self.vector(depth - 1)),
            _ => {
                let (left, right) = (self.scalar(depth - 1, items), self.scalar(depth - 1, items));
                format!("({left} {} {right})", self.operator())
            }
        }
    }

    fn cell(&mut self) -> String {
        match (self.below(120), self.int) {
            (0, true) => MAX.into(),
            (1, true) => "-9223372036854775808".into(),
            (2, true) => "3037000500".into(),
            (0, false) => self.huge.into(),
            (1, false) => format!("-{}", self.huge),
            (2, false) => "0".into(),
            (_, true) => (self.below(41) as i64 - 20).to_string(),
            (_, false) => format!("{}.{}", self.below(9), self.below(4) * 25),
        }
    }
}

/// `TESSERA_MAP_SEED` replays another draw.
fn generated(element: &'static str, seed: u64) {
    let seed = std::env::var("TESSERA_MAP_SEED").map_or(seed, |seed| seed.parse().unwrap());
    let packaged = Packaged::new();
    let programs: Vec<_> = (0..14).collect();
    let outcomes = std::sync::Mutex::new([0, 0]);
    each(&programs, |&index| {
        let mut draw = Draw {
            state: seed ^ (index as u64) << 32,
            int: element == "Int",
            huge: if element == "F32" { "3e38" } else { "1.7e308" },
        };
        let (result, body) = if index % 3 == 0 {
            ("Vec F64 m", draw.scalar(DEPTH, &[]))
        } else {
            ("Matrix F64 m n", draw.vector(DEPTH))
        };
        let signature = format!("Matrix F64 m n × Vec F64 n → {result}");
        let source = format!(
            "f(x,k) : {} ← mapRows(r ↦ {body}, x)\n",
            signature.replace("F64", element)
        );
        let inputs: Vec<_> = [
            (0, 2),
            (1, 1),
            (2, 0),
            (1, 4),
            (3, 2),
            (5, 3),
            (9, 1),
            (40, 4),
            (40, 4),
            (900, 3),
        ]
        .into_iter()
        .map(|(rows, columns)| {
            let cells: Vec<_> = (0..(rows + 1) * columns).map(|_| draw.cell()).collect();
            (format!("m={rows},n={columns}"), cells.join(" "))
        })
        .collect();
        let inputs: Vec<_> = inputs
            .iter()
            .map(|(d, i)| (d.as_str(), i.as_str()))
            .collect();
        let name = format!("generated-{element}-{index}");
        let mut program = packaged.program(&name, &source);
        program.stock = false;
        // Fusion keeps fewer of the values that a block of items reads.
        program.fusion = index % 2 == 1;
        eprintln!("{name}: {source}");
        let (runs, limited) = packaged.compare_counted(&program, &inputs);
        let passed = runs.iter().filter(|run| run.status.success()).count();
        let mut outcomes = outcomes.lock().unwrap();
        outcomes[0] += runs.len() - passed + limited;
        outcomes[1] += passed - limited;
    });
    let [failed, passed] = outcomes.into_inner().unwrap();
    eprintln!("{element} seed {seed}: {passed} successes, {failed} failures");
    assert!(failed >= 10 && passed >= 40, "{passed} and {failed}");
}

#[test]
fn generated_integer_maps_match() {
    generated("Int", 1);
}

#[test]
fn generated_real_maps_match() {
    generated("F64", 2);
}

#[test]
fn generated_f32_maps_match() {
    generated("F32", 3);
}

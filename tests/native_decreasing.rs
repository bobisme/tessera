//! `loopDecreasing` in native programs: the results of `tessera run`, and the same
//! report where a size does not get smaller (bn-1wed8).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, Program, each};

type Case = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

const PROGRAMS: &[Case] = &[
    // The example of the stable guide.
    (
        "gcd",
        "use std.math as math\nuse std.math (remainder)\n\ngcd(a: Int, b: Int) → Int ←\n  loopDecreasing((a, b), ((x, y)) ↦ math.abs(y), ((x, y)) ↦\n    if y = 0 then Stop(x) else Continue((y, remainder(x, y))))\n\nmain(a: Int, b: Int) → Int ← gcd(a, b)\n",
        &[
            ("", "[12,18]"),
            ("", "[0,0]"),
            ("", "[-12,18]"),
            ("", "[7,-3]"),
            ("", "[9223372036854775807,2]"),
            ("", "[1,9223372036854775807]"),
        ],
    ),
    (
        "number",
        "main(n: Int) → Int ← loopDecreasing(n, k ↦ k, k ↦ if k > 0 then Continue(k - 1) else Stop(k))\n",
        &[
            ("", "5"),
            ("", "0"),
            ("", "-1"),
            ("", "-9223372036854775808"),
            ("", "100000"),
        ],
    ),
    (
        "same",
        "main(n: Int) → Int ← loopDecreasing(n, k ↦ k, k ↦ if k > 2 then Continue(k - 1) else Continue(k))\n",
        &[("", "5"), ("", "0")],
    ),
    // Sizes that rise, stay and go below zero.
    (
        "below",
        "main(n: Int, by: Int) → Int ← loopDecreasing(n, k ↦ k, k ↦ Continue(k - by))\n",
        &[
            ("", "[5,3]"),
            ("", "[5,-3]"),
            ("", "[0,9223372036854775807]"),
            ("", "[1,9223372036854775807]"),
            ("", "[0,1]"),
        ],
    ),
    // The size without its sign has 64 bits.
    (
        "smallest",
        "main(n: Int) → Int ← loopDecreasing(n, k ↦ if k > 0 then k else -9223372036854775807 - 1, k ↦ Continue(k - 5))\n",
        &[("", "5"), ("", "3")],
    ),
    (
        "list",
        "next(left: Seq String, text: String) → Transition (Seq String, String) String ← match left\n  [] → Stop(text)\n  [x, ..rest] → Continue((rest, f\"{x}{text}\"))\nmain(xs: Seq String) → String ← loopDecreasing((xs, \"\"), ((left, _)) ↦ length(left), ((left, text)) ↦ next(left, text))\n",
        &[
            ("", "[[\"a\",\"b\",\"c\"]]"),
            ("", "[[]]"),
            ("", "[[\"x\"]]"),
        ],
    ),
    (
        "sort",
        "main(xs: Seq Int) → Seq Int ← loopDecreasing(xs, ys ↦ length(ys), ys ↦ if length(ys) < 3 then Stop(sort(ys)) else Continue(slice(1, length(ys), ys)))\n",
        &[("", "[[5,4,3,2,1]]"), ("", "[[]]")],
    ),
    (
        "record",
        "type S ← ⟨left: Int ∥ seen: Seq Int⟩\nmain(n: Int) → Seq Int ← loopDecreasing(⟨left: n ∥ seen: [n]⟩, s ↦ s.left, s ↦ if s.left ≤ 1 then Stop(s.seen) else Continue(⟨left: quotient(s.left, 2) ∥ seen: [quotient(s.left, 2), ..s.seen]⟩))\n",
        &[("", "100"), ("", "1"), ("", "-4")],
    ),
    (
        "options",
        "main(n: Int) → Option String ← loopDecreasing((n, None()), ((k, _)) ↦ k, ((k, o)) ↦ if k = 0 then Stop(o) else Continue((k - 1, Some(f\"{k}\"))))\n",
        &[("", "3"), ("", "0")],
    ),
    (
        "nested",
        "inner(n: Int) → Int ← loopDecreasing((n, 0), ((k, _)) ↦ k, ((k, t)) ↦ if k = 0 then Stop(t) else Continue((k - 1, t + k)))\nmain(n: Int) → Int ← loopDecreasing((n, 0), ((k, _)) ↦ k, ((k, t)) ↦ if k = 0 then Stop(t) else Continue((k - 1, t + inner(k))))\n",
        &[("", "4"), ("", "0")],
    ),
    (
        "mapped",
        "down(n: Int) → Int ← loopDecreasing(n, k ↦ k, k ↦ if k < 3 then Stop(k) else Continue(if k = 7 then 8 else k - 3))\nmain(xs: Seq Int) → Seq Int ← map(down, xs)\n",
        &[
            ("", "[[9,8,0]]"),
            ("", "[[10,2]]"),
            ("", "[[7]]"),
            ("", "[[-1]]"),
        ],
    ),
    (
        "float",
        "main(x: F64) → Int ← loopDecreasing((x, 40), ((_, k)) ↦ k, ((y, k)) ↦ if y < 1.0 then Stop(k) else Continue((y ÷ 2.0, k - 1)))\n",
        &[("", "8.5"), ("", "1e300")],
    ),
    // A function that calls itself may have such a loop.
    (
        "again",
        "use std.math as math\nuse std.math (remainder)\ntype Tree ← Leaf(Int) | Node(Seq Tree)\ngcd(a: Int, b: Int) → Int ← loopDecreasing((a, b), ((x, y)) ↦ math.abs(y), ((x, y)) ↦ if y = 0 then Stop(x) else Continue((y, remainder(x, y))))\nall(t: Tree) → Int ← match t\n  Leaf(n) → n\n  Node(ts) → fold((a, u) ↦ gcd(a, all(u)), 0, ts)\nmain(xs: Seq Int) → Int ← all(Node([Node(map(x ↦ Leaf(x), xs)), Leaf(12)]))\n",
        &[("", "[[18,24]]"), ("", "[[]]")],
    ),
    (
        "i64",
        "main(n: I64) → I64 ← loopDecreasing(n, k ↦ k, k ↦ if k > 4 then Continue(k - 4) else Stop(k))\n",
        &[("", "9"), ("", "-3")],
    ),
    (
        "words",
        "main(n: Int) → String ← loopDecreasing(n, k ↦ k, k ↦ if k < 2 then Stop(f\"{k}\") else Continue(k - 2))\n",
        &[("", "9")],
    ),
    // Only run has sizes beyond 64 bits.
    (
        "big",
        "main(n: Int) → Int ← loopDecreasing(n × n × n, k ↦ k, k ↦ if k < 100 then Stop(k) else Continue(quotient(k, 100)))\n",
        &[("", "1000"), ("", "99999999")],
    ),
];

#[test]
fn loops_with_a_size_match() {
    let packaged = Packaged::new();
    each(PROGRAMS, |&(name, source, inputs)| {
        // Stock Rust has no functions that call themselves.
        let program = Program {
            stock: name != "again",
            ..packaged.program(name, source)
        };
        let runs = packaged.compare(&program, inputs);
        // The sizes of these are wrong for every input.
        let ends = runs.iter().any(|run| run.status.success());
        assert_eq!(
            ends,
            !["same", "below", "smallest"].contains(&name),
            "{name}"
        );
    });
}

/// Each round takes its size first and compares it, and only then calls the step.
#[test]
fn sizes_and_steps_keep_their_order() {
    let packaged = Packaged::new();
    let source = "use std.io (printOrFail)\nsize(k: Int) → Int ←\n  printOrFail(f\"size {k}\")\n  k\nstep(k: Int) → Transition Int Int ←\n  printOrFail(f\"step {k}\")\n  if k = 1 then Continue(1) else if k = 2 then Stop(9) else Continue(k - 2)\nmain(n: Int) → Int ← loopDecreasing(n, size, step)\n";
    let program = Program {
        effects: true,
        stock: false,
        ..packaged.program("print", source)
    };
    let runs = packaged.compare(&program, &["6", "5", "0", "-1"].map(|input| ("", input)));
    let text = |at: usize| String::from_utf8(runs[at].stdout.clone()).unwrap();
    assert!(text(0).starts_with("size 6\nstep 6\nsize 4\nstep 4\nsize 2\nstep 2\n"));
    assert_eq!(
        text(1),
        "size 5\nstep 5\nsize 3\nstep 3\nsize 1\nstep 1\nsize 1\n"
    );
}

#[test]
fn a_task_has_such_a_loop() {
    let packaged = Packaged::new();
    let program = Program {
        effects: true,
        stock: false,
        ..packaged.program("task", "use std.task as task\ndown(n: Int, u: Unit) → Int ← loopDecreasing(n, k ↦ k, k ↦ if k = 0 then Stop(5) else Continue(if k = 9 then 9 else k - 1))\nmain(n: Int) → Int ← match task.scope(u ↦ task.join(task.spawn(down(n), [])))\n  Some(x) → x\n  None() → 0\n")
    };
    let runs = packaged.compare(&program, &["4", "12"].map(|input| ("", input)));
    assert_eq!(runs.iter().filter(|run| run.status.success()).count(), 1);
}

/// The size of the smallest Int of 64 bits has 65, so these loops of the library
/// take their first step before they start.
#[test]
fn library_loops_take_the_smallest_int() {
    let packaged = Packaged::new();
    let source = "use std.math as math\nuse std.text as text\n\nmain(a: Int, b: Int) → (Int, String) ← (math.gcd(a, b), text.formatIntBase(a, 7))\n";
    let program = packaged.program("smallest", source);
    let inputs = [
        "[-9223372036854775808,6]",
        "[6,-9223372036854775808]",
        "[-9223372036854775807,-9223372036854775808]",
    ];
    let (runs, at_limit) = packaged.compare_counted(&program, &inputs.map(|input| ("", input)));
    assert!(runs.iter().all(|run| run.status.success()), "{runs:?}");
    assert_eq!(at_limit, 0, "native builds stop at none of these");
}

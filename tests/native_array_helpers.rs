//! Helpers that take and return only numeric arrays, called by programs with
//! text or records (bn-1xv0o), in packaged Cranelift and LLVM builds. The
//! interpreter evaluates such a helper with the array evaluator.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, call, diagnostic, each, text};
use std::process::Command;

const BIG: &str = "9223372036854775807";

/// Compare each program with the interpreter, in JSON and as text.
fn agree(cases: &[(&str, &str, &[&str])]) {
    let packaged = Packaged::new();
    each(cases, |&(name, source, inputs)| {
        let mut program = packaged.program(name, &source.replace("BIG", BIG));
        program.stock = false;
        program.effects = source.contains("printOrFail");
        let inputs: Vec<_> = inputs.iter().map(|i| i.replace("BIG", BIG)).collect();
        let inputs: Vec<_> = inputs.iter().map(|input| ("", input.as_str())).collect();
        packaged.compare(&program, &inputs);
    });
}

#[test]
fn every_operation_on_ints_matches_run() {
    let pair = "main(a, b, s) : Matrix Int _ _ × Matrix Int _ _ × String →";
    let source = |helper: &str, result: &str| {
        format!("{helper}\n{pair} ({result}, String) ← (f(a, b), s)\n")
    };
    let two = "f(a, b) : Matrix Int n k × Matrix Int k m →";
    let same = "f(a, b) : Matrix Int n k × Matrix Int n k →";
    let sources = [
        (
            "product",
            source(&format!("{two} Matrix Int n m ← a @ b"), "Matrix Int _ _"),
        ),
        ("total", source(&format!("{two} Int ← a @ b → sum"), "Int")),
        (
            "transposed",
            source(
                &format!("{two} Matrix Int m n ← a @ b → transpose"),
                "Matrix Int _ _",
            ),
        ),
        (
            "elementwise",
            source(
                &format!("{same} Matrix Int n k ← (a - b) * a + 3"),
                "Matrix Int _ _",
            ),
        ),
        (
            "columns",
            source(
                &format!("{same} Vec Int k ← a * b → sumAxis 0"),
                "Vec Int _",
            ),
        ),
        (
            "rows",
            source(
                &format!("{same} Vec Int n ← a * b → sumAxis 1"),
                "Vec Int _",
            ),
        ),
        (
            "flat",
            source(&format!("{same} Vec Int _ ← a + b → flatten"), "Vec Int _"),
        ),
        (
            "length",
            source(
                &format!("{same} Int ← length(a → sumAxis 0) * sum(b)"),
                "Int",
            ),
        ),
    ];
    let inputs: &[&str] = &[
        "[[[1,2],[3,4]],[[5,6],[7,8]],\"s\"]",
        "[[[1,2,3]],[[1,2,3]],\"s\"]",
        "[[[1,2,3]],[[1],[2],[3]],\"s\"]",
        "[[[BIG,1],[1,1]],[[2,1],[1,1]],\"s\"]",
        "[[[BIG,1],[1,1]],[[1,1],[1,1]],\"s\"]",
        "[[[1,1],[1,-BIG]],[[1,1],[3,2]],\"s\"]",
        "[[[],[]],[[],[]],\"s\"]",
    ];
    let cases: Vec<_> = sources
        .iter()
        .map(|(name, source)| (*name, source.as_str(), inputs))
        .collect();
    agree(&cases);
}

/// Extents that no type proves equal are compared when the helper runs.
#[test]
fn extents_are_compared_and_repeated() {
    agree(&[
        (
            "fixed",
            "f(a) : Matrix Int n 2 → Vec Int 2 ← a → sumAxis 0\nmain(a, s) : Matrix Int _ _ × String → (Vec Int _, String) ← (f(a), s)\n",
            &["[[[1,2],[3,4]],\"s\"]", "[[[1,2,3]],\"s\"]"],
        ),
        (
            // The length of a flattened array is a product.
            "flattened",
            "f(a) : Matrix Int n k → (Vec Int _, Int) ←\n  b ← a → flatten\n  (b + 1, length(b))\nmain(a, s) : Matrix Int _ _ × String → (Vec Int _, Int, String) ←\n  (b, c) ← f(a)\n  (b, c, s)\n",
            &["[[[1,2],[3,4],[5,6]],\"s\"]", "[[[],[]],\"s\"]"],
        ),
        (
            // Nothing follows the inner call, so the comparison is the last
            // thing that the outer helper does.
            "last",
            "g(a) : Vec Int 2 → Vec Int 2 ← a\nf(a) : Matrix Int n k → Vec Int 2 ← g(a → sumAxis 0)\nmain(a, s) : Matrix Int _ _ × String → (Vec Int _, String) ← (f(a), s)\n",
            &["[[[1,2]],\"s\"]", "[[[1,2,3]],\"s\"]"],
        ),
        (
            "sized",
            "f(a) : Vec I64 n → (Vec I64 n, I64) ← (a * a, a → sum)\nmain(a, s) : Vec I64 _ × String → (Vec I64 _, I64, String) ←\n  (b, c) ← f(a)\n  (b, c, s)\n",
            &["[[1,2],\"s\"]", "[[BIG],\"s\"]", "[[BIG,1],\"s\"]"],
        ),
        (
            // Two operands that disagree, or repeat along either axis.
            "broadcast",
            "f(a, b) : Matrix Int n k × Vec Int m → Matrix Int _ _ ← a + b\nmain(a, b, s) : Matrix Int _ _ × Vec Int _ × String → (Matrix Int _ _, String) ← (f(a, b), s)\n",
            &[
                "[[[1,2]],[1,2],\"s\"]",
                "[[[1,2]],[5],\"s\"]",
                "[[[1],[2]],[5,6,7],\"s\"]",
                "[[[1,2]],[1,2,3],\"s\"]",
                "[[[1,2,3]],[1,2],\"s\"]",
                "[[[1,BIG]],[1],\"s\"]",
            ],
        ),
        (
            // The inner helper is part of the outer one, and its extents are
            // compared where it is called.
            "nested",
            "g(a) : Vec Int 2 → Vec Int 2 ← a * a\nf(a) : Matrix Int n k → (Vec Int 2, Vec Int 2) ← (g(a → sumAxis 0), g(a → sumAxis 1))\nmain(a, s) : Matrix Int _ _ × String → (Vec Int _, Vec Int _, String) ←\n  (x, y) ← f(a)\n  (x, y, s)\n",
            &[
                "[[[1,2],[3,4]],\"s\"]",
                "[[[1,2]],\"s\"]",
                "[[[1],[2]],\"s\"]",
                "[[[BIG,2],[0,4]],\"s\"]",
            ],
        ),
    ]);
}

/// The count that `run` reports is the first partial product above the limit.
#[test]
fn an_array_beyond_the_element_limit_is_refused_before_it_is_allocated() {
    let ones = |n: usize| vec!["1"; n].join(",");
    let column = |n: usize| vec!["[1]"; n].join(",");
    let input = |n, m| format!("[[{}],[[{}]],\"s\"]", column(n), ones(m));
    let [above, below] = [input(4097, 4097), input(4096, 4096)];
    agree(&[
        (
            "product",
            "f(a, b) : Matrix Int n 1 × Matrix Int 1 m → Int ← a @ b → sum\nmain(a, b, s) : Matrix Int _ _ × Matrix Int _ _ × String → (Int, String) ← (f(a, b), s)\n",
            &[&above, &below],
        ),
        (
            "broadcast",
            "f(a, b) : Matrix Int n 1 × Matrix Int 1 m → Vec Int m ← a + b → sumAxis 0\nmain(a, b, s) : Matrix Int _ _ × Matrix Int _ _ × String → (Vec Int _, String) ← (f(a, b), s)\n",
            &[&above, &below],
        ),
    ]);
}

#[test]
fn arrays_of_rank_three_match_run() {
    let one = |body: &str, result: &str| {
        format!(
            "f(a) : Array Int [p,n,k] → {result} ← {body}\nmain(a, s) : Array Int [_,_,_] × String → ({}, String) ← (f(a), s)\n",
            result.replace(['p', 'n', 'k'], "_").replace("I_t", "Int"),
        )
    };
    let axes = ["Matrix Int n k", "Matrix Int p k", "Matrix Int p n"].map(|result| {
        let axis = ["Matrix Int n k", "Matrix Int p k", "Matrix Int p n"]
            .iter()
            .position(|r| *r == result);
        one(&format!("a → sumAxis {}", axis.unwrap()), result)
    });
    let two = |a: &str, b: &str, result: &str, body: &str| {
        format!(
            "f(a, b) : Array Int [{a}] × Array Int [{b}] → Array Int [{result}] ← {body}\nmain(a, b, s) : Array Int [_,_,_] × Array Int [_,_,_] × String → (Array Int [_,_,_], String) ← (f(a, b), s)\n"
        )
    };
    let batches = two("p,n,k", "p,k,m", "p,n,m", "a @ b");
    let repeated = two("p,1,k", "1,n,1", "p,n,k", "a * b");
    let single: &[&str] = &[
        "[[[[1,2,3],[4,5,6]],[[7,8,9],[10,11,12]]],\"s\"]",
        "[[[[1,2,3],[4,5,6]],[[BIG,8,9],[10,11,BIG]]],\"s\"]",
    ];
    agree(&[
        ("first", &axes[0], single),
        ("middle", &axes[1], single),
        ("last", &axes[2], single),
        (
            "batches",
            &batches,
            &[
                "[[[[1,2],[3,4]],[[5,6],[7,8]]],[[[1],[2]],[[3],[4]]],\"s\"]",
                "[[[[1,2],[3,4]],[[5,6],[7,BIG]]],[[[1],[2]],[[3],[4]]],\"s\"]",
                "[[[[1,2]]],[[[1],[2]],[[3],[4]]],\"s\"]",
            ],
        ),
        (
            "repeated",
            &repeated,
            &[
                "[[[[1,2]],[[3,4]]],[[[5],[6],[7]]],\"s\"]",
                "[[[[1,2]],[[3,BIG]]],[[[5],[1],[7]]],\"s\"]",
            ],
        ),
    ]);
    // Two of the three extents alone are too many.
    let pairs = vec!["[1,1]"; 4097].join(",");
    let input = format!("[[{}],[[{pairs}]],\"s\"]", vec!["[[1]]"; 4096].join(","));
    let source = "f(a, b) : Array Int [n,1,1] × Array Int [1,k,m] → Int ← a + b → sum\nmain(a, b, s) : Array Int [_,_,_] × Array Int [_,_,_] × String → (Int, String) ← (f(a, b), s)\n";
    agree(&[("limited", source, &[&input])]);
}

/// Every array that comes back has storage of its own.
#[test]
fn a_helper_can_return_an_argument_or_one_array_twice() {
    agree(&[
        (
            "argument",
            "f(a) : Vec Int n → (Vec Int n, Vec Int n) ← (a, a)\nmain(a, s) : Vec Int _ × String → (Vec Int _, Vec Int _, Vec Int _) ←\n  (b, c) ← f(a)\n  (a, b, c)\n",
            &["[[1,2],\"s\"]", "[[],\"s\"]"],
        ),
        (
            "twice",
            "f(a) : Matrix Int n k → (Matrix Int n k, Vec Int _, Matrix Int n k) ←\n  b ← a + 1\n  (b, b → flatten, b)\nmain(a, s) : Matrix Int _ _ × String → (Matrix Int _ _, Vec Int _, Matrix Int _ _) ← f(a)\n",
            &["[[[1,2],[3,4]],\"s\"]"],
        ),
    ]);
}

/// One function serves all calls, and each failure names its own call.
#[test]
fn a_failure_names_the_call_and_keeps_its_place_among_others() {
    agree(&[
        (
            "calls",
            "f(a) : Vec Int n → Vec Int n ← a + 1\ng(a) : Vec Int n → Vec Int n ← a + 2\nmain(a, s) : Vec Int _ × String → (Vec Int _, String) ←\n  b ← f(a)\n  c ← g(b)\n  d ← f(c)\n  (if length(s) > 1 then f(d) else d, s)\n",
            &[
                "[[1],\"s\"]",
                "[[BIG],\"s\"]",
                "[[9223372036854775805],\"s\"]",
                "[[9223372036854775804],\"s\"]",
                "[[9223372036854775803],\"st\"]",
            ],
        ),
        (
            // A body of value code that two calls share, with a call inside.
            "inside",
            "f(a) : Vec Int n → Vec Int n ← a + 1\nw(a, s) : Vec Int _ × String → (Vec Int _, String) ←\n  b ← f(a)\n  (f(b), f\"{s}{sum(b)}\")\nmain(a, s) : Vec Int _ × String → (Vec Int _, String) ←\n  (b, t) ← w(a, s)\n  w(b, t)\n",
            &[
                "[[1],\"s\"]",
                "[[BIG],\"s\"]",
                "[[9223372036854775806],\"s\"]",
                "[[9223372036854775805],\"s\"]",
                "[[9223372036854775804],\"s\"]",
            ],
        ),
        (
            "between",
            "f(a) : Vec Int n → Vec Int n ← a + 1\nmain(a, n, s) : Vec Int _ × Int × String → (Vec Int _, Int) ←\n  q ← quotient(1, n)\n  b ← f(a)\n  (b, quotient(q, n - 1))\n",
            &[
                "[[1],0,\"s\"]",
                "[[BIG],0,\"s\"]",
                "[[BIG],1,\"s\"]",
                "[[1],1,\"s\"]",
                "[[1],2,\"s\"]",
            ],
        ),
        (
            // The loops would be written as one if none called a helper.
            "loops",
            "f(a) : Vec Int n → Vec Int n ← a * a\nmain(xs, v, s) : Seq Int × Vec Int _ × String → (Int, String) ←\n  ys ← map(x ↦ quotient(100, x), xs)\n  zs ← map(y ↦ y + sum(f(v)), ys)\n  (fold((t, z) ↦ t + z, 0, zs), s)\n",
            &[
                "[[1,2],[3],\"s\"]",
                "[[1,0],[BIG],\"s\"]",
                "[[],[BIG],\"s\"]",
                "[[1,2],[BIG],\"s\"]",
            ],
        ),
        (
            "state",
            "use std.seq (range)\nf(a, b) : Vec Int n × Vec Int n → Vec Int n ← a + b\nmain(k, v, s) : Int × Vec Int 2 × String → (Vec Int 2, String) ← (fold((t, i) ↦ f(t, v), v, range(0, k)), s)\n",
            &[
                "[0,[1,2],\"s\"]",
                "[5,[1,2],\"s\"]",
                "[70,[1152921504606846976,2],\"s\"]",
            ],
        ),
    ]);
}

/// Failures in a clause have the class of the clause, also those of a helper
/// that the body calls too.
#[test]
fn a_clause_of_a_contract_can_call_a_helper() {
    agree(&[(
        "clause",
        "f(a) : Vec Int n → Vec Int n ← a * a\ntotal(v) : Vec Int _ → Int ← sum(f(v))\ntop(v, s) : Vec Int _ × String → Result Int String\n  spec\n    requires total(v) > 3\n    ensures isOk(result)\n  ←\n    Ok(total(v))\nmain(v, s) : Vec Int _ × String → Result Int String ← top(v, s)\n",
        &["[[2],\"s\"]", "[[1],\"s\"]", "[[BIG],\"s\"]"],
    )]);
}

#[test]
fn effects_and_tasks_can_surround_a_helper() {
    agree(&[
        (
            "printed",
            "use std.io (printOrFail as print)\nf(a) : Vec Int n → Vec Int n ← a + 1\nmain(a, s) : Vec Int _ × String → (Vec Int _, String) ←\n  _ ← print(\"before\")\n  b ← f(a)\n  _ ← print(f\"sum {sum(b)}\")\n  c ← f(b)\n  (c, s)\n",
            &[
                "[[1,2],\"s\"]",
                "[[BIG],\"s\"]",
                "[[9223372036854775806],\"s\"]",
            ],
        ),
        (
            "tasks",
            "use std.task as task\nf(a) : Vec Int n → Vec Int n ← a * a\nwork(v, unit) : Vec Int _ × Unit → Int ← sum(f(v))\nmain(v, w, s) : Vec Int _ × Vec Int _ × String → (Int, Int, String) ←\n  (a, b) ← task.both(work(v), work(w), [])\n  (a, b, s)\n",
            &[
                "[[1,2],[3],\"s\"]",
                "[[BIG],[3],\"s\"]",
                "[[1],[BIG,1],\"s\"]",
                "[[BIG],[BIG],\"s\"]",
            ],
        ),
    ]);
}

/// An array is released once nothing reads it, so a long chain of steps needs
/// memory for two at a time. The steps make 40 arrays of 16 MB.
#[test]
fn a_chain_of_steps_does_not_keep_its_arrays() {
    let steps: String = (1..40)
        .map(|at| format!("  t{at} ← t{} + 1\n", at - 1))
        .collect();
    let source = format!(
        "f(a, b) : Matrix Int n 1 × Matrix Int 1 m → Int ←\n  t0 ← a + b\n{steps}  t39 → sum\nmain(n, s) : Int × String → (Int, String) ←\n  ones ← map(i ↦ [1], seq.range(0, n))\n  (f(stack(ones), stack([map(i ↦ 1, seq.range(0, n))])), s)\n",
    );
    let packaged = Packaged::new();
    let program = packaged.program("chain", &format!("use std.seq\n{source}"));
    for backend in packaged::backends() {
        let (built, binary) = packaged.build(&program, backend);
        assert!(built.status.success(), "{backend}: {built:?}");
        let run = |kilobytes: u32| {
            let mut command = Command::new("sh");
            command.args([
                "-c",
                &format!("ulimit -v {kilobytes} && exec \"$0\" --json"),
            ]);
            call(command.arg(&binary), "[1448,\"s\"]")
        };
        let output = run(200_000);
        let sum = 1448 * 1448 * 41;
        assert_eq!(
            text(&output.stdout).trim(),
            format!("⟨result: ({sum}, \"s\")⟩"),
            "{output:?}"
        );
        // Without room for one of them, the program says so.
        let failure = diagnostic(&run(16_000));
        assert_eq!(failure["class"], "host_abort", "{failure}");
        assert_eq!(
            failure["message"],
            "host allocator refused native array storage"
        );
        assert_eq!(failure["operation"], "add", "{failure}");
    }
}

/// Refuses the allocation that it is told, and none after it. The program
/// prints `armed` first.
const REFUSE: &str = r#"
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdlib.h>
#include <string.h>
#include <sys/syscall.h>
#include <unistd.h>
static long left = -1;
static int refuse(void) { return left >= 0 && left-- == 0; }
void *calloc(size_t n, size_t size) {
    static void *(*next)(size_t, size_t);
    if (refuse()) return 0;
    if (!next) next = dlsym(RTLD_NEXT, "calloc");
    return next(n, size);
}
ssize_t write(int file, const void *bytes, size_t n) {
    if (n > 4 && !memcmp(bytes, "armed", 5)) left = atol(getenv("REFUSE"));
    return syscall(SYS_write, file, bytes, n);
}
"#;

/// Whichever allocation is refused, the helper releases what it has and the
/// program reports it.
#[test]
fn any_allocation_of_a_helper_can_be_refused() {
    let packaged = Packaged::new();
    let library = packaged.preload("refuse", REFUSE);
    let mut program = packaged.program(
        "refused",
        "use std.io (printOrFail as print)\nf(a) : Matrix Int n k → (Matrix Int k n, Vec Int n, Matrix Int n k) ←\n  b ← a * a\n  (b → transpose, b + a → sumAxis 1, a)\nmain(a, s) : Matrix Int _ _ × String → (Int, Int, Int) ←\n  _ ← print(\"armed\")\n  (x, y, z) ← f(a)\n  (length(x), sum(y), length(z))\n",
    );
    program.effects = true;
    for backend in packaged::backends() {
        let (built, binary) = packaged.build(&program, backend);
        assert!(built.status.success(), "{backend}: {built:?}");
        let mut refusals = 0;
        for refused in 0..12 {
            let mut command = Command::new(&binary);
            command
                .args(["--stdout", "--json"])
                .env("LD_PRELOAD", &library);
            command.env("REFUSE", refused.to_string());
            let output = call(&mut command, "[[[1,2],[3,4],[5,6]],\"s\"]");
            if output.status.success() {
                assert!(
                    text(&output.stdout).ends_with("⟨result: (2, 112, 3)⟩\n"),
                    "{output:?}"
                );
                continue;
            }
            let failure = diagnostic(&output);
            assert_eq!(
                failure["class"], "host_abort",
                "{backend} {refused}: {failure}"
            );
            refusals += 1;
        }
        // The square, the sum, the transpose, the row sums and the copy.
        assert!((5..12).contains(&refusals), "{backend}: {refusals}");
    }
}

/// What the array evaluator has and native helpers lack is refused by name.
#[test]
fn unsupported_helpers_are_refused_by_name() {
    let packaged = Packaged::new();
    let main = "main(a, s) : Vec Int _ × String → (Vec Int _, String) ← (f(a), s)\n";
    let cases = [
        (
            "mapped",
            "f(a) : Vec Int n → Vec Int n ← map(x ↦ x + x, a)\n",
            "map",
        ),
        (
            "bounded",
            "f(a) : Vec Int[0..9] n → Vec Int n ← a + 1\n",
            "array_call",
        ),
    ];
    let whys = [
        "cannot call a helper that uses 'map' yet",
        "bounds its items",
    ];
    for ((name, helper, operation), why) in cases.into_iter().zip(whys) {
        let program = packaged.program(name, &format!("{helper}{main}"));
        packaged.refuses(&program, ("", "[[1,2],\"s\"]"), (operation, why));
    }
    let floats = "f(a) : Vec F64 n → Vec F64 n ← a + 1\nmain(a, s) : Vec F64 _ × String → (Vec F64 _, String) ← (f(a), s)\n";
    let program = packaged.program("floats", floats);
    let why = "cannot call a helper that takes arrays of F64 yet";
    packaged.refuses(&program, ("", "[[1,2],\"s\"]"), ("array_call", why));
    let matrix = "f(a) : Matrix Int 2 3 → Matrix Int 3 2 ← a → reshape [3, 2]\nmain(a, s) : Matrix Int 2 3 × String → (Matrix Int 3 2, String) ← (f(a), s)\n";
    let program = packaged.program("reshaped", matrix);
    packaged.refuses(
        &program,
        ("", "[[[1,2,3],[4,5,6]],\"s\"]"),
        ("reshape", "cannot call a helper that uses 'reshape' yet"),
    );
    // The language keeps contracts out of these helpers.
    let source = "f(a) : Vec Int n → Vec Int n\n  spec\n    requires sum(a) > 0\n  ←\n    a + 1\n";
    let program = packaged.program("contract", &format!("{source}{main}"));
    let mut check = Command::new(env!("CARGO_BIN_EXE_tessera"));
    let checked = call(
        check.arg("run").arg(&program.source).arg("-"),
        "[[1],\"s\"]",
    );
    assert!(!checked.status.success(), "{checked:?}");
    assert!(
        text(&checked.stderr).contains("does not support contracts"),
        "{checked:?}"
    );
}

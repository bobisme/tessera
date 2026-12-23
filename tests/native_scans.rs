//! `scan` over states of any type that packaged native programs can store
//! (bn-3iu2z). Each state is copied into the result before the next step.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, Program, each, text};
use std::path::PathBuf;

/// `quotient(12, x)` fails at a 0, after some states or before any.
const ITEMS: &[(&str, &str)] = &[
    ("", "[[]]"),
    ("", "[[3,1,4,1,5]]"),
    ("", "[[3,0,4]]"),
    ("", "[[0]]"),
];

/// A name, the type of the state, its seed and a step over the state `s` and
/// an Int `x`.
type State = (&'static str, &'static str, &'static str, &'static str);

const STATES: &[State] = &[
    ("bool", "Bool", "true", "s = (quotient(12, x) > 3)"),
    ("f64", "F64", "0.5", "s / 2.0 + toReal(quotient(12, x))"),
    ("text", "String", "\"seed\"", "f\"{s}{quotient(12, x)},\""),
    ("words", "(Int, Int)", "(7, 8)", "(s.1, quotient(12, x))"),
    // The old state moves on, once or twice.
    (
        "swap",
        "(String, String)",
        "(\"a\", \"b\")",
        "(s.1, f\"{s.0}{quotient(12, x)}\")",
    ),
    ("twice", "(String, String)", "(\"a\", \"b\")", "(s.1, s.1)"),
    (
        "record",
        "⟨n: Int ∥ s: String ∥ xs: Seq Int⟩",
        "⟨n: 0 ∥ s: \"\" ∥ xs: xs⟩",
        "⟨n: quotient(12, x) ∥ s: f\"{s.s}{x}\" ∥ xs: append(s.xs, [x])⟩",
    ),
    ("grow", "Seq Int", "xs", "append(s, [quotient(12, x)])"),
    // The step returns its state, or a value from outside the scan.
    ("keep", "Seq Int", "xs", "if x = 1 then s else xs"),
    (
        "lists",
        "Seq String",
        "[\"q\"]",
        "if x = 1 then s else [f\"{quotient(12, x)}\"]",
    ),
    // Cut inside a character, so that the bytes are not UTF-8.
    (
        "bytes",
        "Bytes",
        "slice(1, 2, encodeUtf8(\"é\"))",
        "if quotient(12, x) = 12 then s else slice(1, 3, encodeUtf8(f\"é{x}\"))",
    ),
    (
        "counted",
        "(Bytes, Int)",
        "(encodeUtf8(\"\"), 0)",
        "(slice(1, 3, encodeUtf8(f\"é{quotient(12, x)}\")), s.1 + length(s.0))",
    ),
    (
        "chunks",
        "(Seq Bytes, Bytes)",
        "([], slice(0, 1, encodeUtf8(\"é\")))",
        "(append(s.0, [s.1]), slice(1, 3, encodeUtf8(f\"é{quotient(12, x)}\")))",
    ),
    (
        "map",
        "Map Int String",
        "mapFromEntries([(9, \"z\")])",
        "mapInsert(x, f\"v{quotient(12, x)}\", s)",
    ),
    (
        "nested",
        "Seq (Seq Int)",
        "[]",
        "scan((t, y) ↦ append(t, [quotient(y, x), length(s)]), [], xs)",
    ),
];

#[test]
fn states_of_every_kind_match() {
    let packaged = Packaged::new();
    each(STATES, |&(name, ty, seed, step)| {
        let source = format!(
            "use std.seq (append)\nmain(xs) : Seq Int → Seq ({ty}) ← scan((s, x) ↦ {step}, {seed}, xs)\n"
        );
        let mut program = packaged.program(name, &source);
        // Stock Rust shares one loop for every state.
        program.stock = matches!(name, "record" | "map");
        let results = packaged.compare(&program, ITEMS);
        assert!(results[1].status.success(), "{name}: {:?}", results[1]);
    });
}

/// An Err in the state is a value: the scan goes on. A case may have no cells.
#[test]
fn sums_as_states_match() {
    let packaged = Packaged::new();
    let programs = [
        (
            "result",
            "f(s, x) : Result Int String × Int → Result Int String ←\n  v ← s?\n  if x = 4 then Err(f\"bad {v}\") else Ok(v + quotient(12, x))\nmain(xs) : Seq Int → Seq (Result Int String) ← scan(f, Ok(0), xs)\n",
        ),
        (
            "variant",
            "type V ← A() | B(Int, String) | C(Seq String)\nf(s, x) : V × Int → V ← match s\n  A → B(quotient(12, x), \"b\")\n  B(n, t) → C([t, f\"{n}\"])\n  C(ts) → if x = 1 then C(ts) else A()\nmain(xs) : Seq Int → Seq V ← scan(f, A(), xs)\n",
        ),
    ];
    each(&programs, |&(name, source)| {
        let results = packaged.compare(&packaged.program(name, source), ITEMS);
        if name == "result" {
            let shown = text(&results[1].stdout);
            assert_eq!(shown.matches("Err(\"bad 16\")").count(), 3, "{shown}");
        }
    });
}

/// `run` compares a state with the extents of its type before the next step.
/// The first of the two failures in the items wins.
#[test]
fn extents_of_a_state_are_compared_in_order() {
    let packaged = Packaged::new();
    let program = packaged.program(
        "extents",
        "f(s, x) : (String, Vec Int 2) × Vec Int _ → (String, Vec Int _) ←\n  (f\"{s.0}{quotient(12, x[0])}\", x)\nmain(z, xs) : Vec Int 2 × Seq (Vec Int _) → Seq (String, Vec Int 2) ← scan(f, (\"\", z), xs)\n",
    );
    let cases = [
        ("", "[[1,2],[]]"),
        ("", "[[1,2],[[3,4],[6,7]]]"),
        ("", "[[1,2],[[3,4],[5],[0,7]]]"),
        ("", "[[1,2],[[3,4],[0,7],[5]]]"),
    ];
    let results = packaged.compare(&program, &cases);
    for (result, expected) in results[2..]
        .iter()
        .zip(["does not match expected [2]", "division by zero"])
    {
        assert!(text(&result.stderr).contains(expected), "{result:?}");
    }
}

/// What the result copies stays usable, and an outer value survives a scan
/// that returns it.
#[test]
fn scans_leave_other_values_in_place() {
    let packaged = Packaged::new();
    let program = packaged.program(
        "captures",
        "main(xs, t, ys) : Seq Int × String × Seq String → (Seq (String, Seq String), Seq Int, String, Seq String) ←\n  all ← scan((s, x) ↦ (t, if quotient(12, x) = 12 then ys else s.1), (\"\", []), xs)\n  (all, map(p ↦ length(p.1), all), t, ys)\n",
    );
    let cases = [
        ("", r#"[[3,1,2],"a captured text",["p","q"]]"#),
        ("", r#"[[3,0,2],"a captured text",["p","q"]]"#),
    ];
    packaged.compare(&program, &cases);
}

/// The machines of `std.machine` keep their snapshots in the state of a scan.
#[test]
fn machine_examples_match() {
    let packaged = Packaged::new();
    let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples");
    let entries = [
        ("order-machine", None, ""),
        ("order-machine", Some("cancelledHistory"), ""),
        ("order-machine", Some("replayCheck"), ""),
        ("execution-limits", None, "[[7,8,9]]"),
    ];
    each(&entries, |&(file, only, input)| {
        let name = format!("{file}-{}", only.unwrap_or("main"));
        let program = Program {
            only,
            source: examples.join(format!("{file}.tes")),
            ..packaged.program(&name, "")
        };
        packaged.compare(&program, &[("", input)]);
    });
    // The step of examples/machine-batch.tes, which itself needs parMap.
    let source = std::fs::read_to_string(examples.join("machine-batch.tes")).unwrap();
    let (head, _) = source.split_once("batchAgrees()").unwrap();
    let main = "main(start, by) : Int × Int → Seq ⟨state: Int ∥ outcome: Result (Option (Seq Int)) String⟩ ←\n  scanMachine(step, start, [Add(3), Ignore(), Reject(\"closed\"), Divide(by), Add(2)])\n";
    let program = packaged.program("batch-step", &format!("{head}{main}"));
    let results = packaged.compare(&program, &[("", "1 2"), ("", "1 0")]);
    assert!(results[0].status.success() && !results[1].status.success());
}

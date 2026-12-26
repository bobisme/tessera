//! The stack that generated functions need (bn-1evza). A task has 1 MiB, and a
//! function that calls itself has 256 MiB for 10,000 calls.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, backends, each, text};
use std::{collections::BTreeMap, fmt::Write, path::Path, process::Command};

/// The frame of each generated function, from the code that makes it.
fn frames(program: &Path) -> BTreeMap<String, usize> {
    let output = Command::new("objdump")
        .args(["-d", "--no-show-raw-insn"])
        .arg(program)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let mut frames = BTreeMap::new();
    let mut function = None;
    for line in text(&output.stdout).lines() {
        if let Some((_, name)) = line.split_once(" <").filter(|_| line.ends_with(">:")) {
            let name = name.trim_end_matches(">:");
            function = name.starts_with("tessera_fn_").then(|| name.to_owned());
            continue;
        }
        let Some(name) = &function else { continue };
        // The return address comes first.
        let frame = frames.entry(name.clone()).or_insert(8);
        let mut words = line.split_whitespace().skip(1);
        match (words.next(), words.next()) {
            (Some("push"), _) => *frame += 8,
            (Some("sub"), Some(operands)) => {
                let Some((size, register)) = operands.split_once(',') else {
                    continue;
                };
                let size = size.strip_prefix("$0x");
                let size = size.and_then(|size| usize::from_str_radix(size, 16).ok());
                match (size, register) {
                    (Some(size), "%rsp") => *frame += size,
                    // A loop over the pages of a large frame. Its own step of a
                    // page is counted above. Other uses of the register subtract
                    // less, or make the frame look too large.
                    (Some(size), "%r11") => *frame += size.saturating_sub(4096),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    assert!(!frames.is_empty(), "no generated function in {program:?}");
    frames
}

/// Each call builds `count` texts, all live until the inner call is back.
fn many_texts(count: usize) -> String {
    let mut source = String::from(
        "use std.seq (range)\nwide(ts: Seq Int, s: String) → Int ← match ts\n  [] → 0\n  [x, ..rest] →\n",
    );
    for i in 0..count {
        writeln!(source, "    a{i} ← f\"{{x}}{{s}}{{length(rest) + {i}}}\"").unwrap();
    }
    let sizes: Vec<_> = (0..count)
        .map(|i| format!("length(toRunes(a{i}))"))
        .collect();
    let sizes = sizes.join(" + ");
    writeln!(source, "    below ← wide(rest, \"b\")\n    below + {sizes}").unwrap();
    source + "main(n: Int) → Int ← wide(range(0, n), \"a\")\n"
}

/// With a slot of its own for every call, LLVM needed 32 KB here and stopped at
/// 7,971 calls.
#[test]
fn many_texts_in_each_call_reach_the_depth() {
    let packaged = Packaged::new();
    let mut program = packaged.program("many-texts", "");
    std::fs::write(&program.source, many_texts(40)).unwrap();
    program.stock = false;
    let runs = packaged.compare(&program, &[("", "9999"), ("", "10000")]);
    assert!(runs[0].status.success(), "{:?}", runs[0]);
    let failure = packaged::diagnostic(&runs[1]);
    assert_eq!(failure["counts"]["observed"], 10_001, "{failure}");
}

/// Limits about twice what each program needs.
#[test]
fn frames_stay_small() {
    let packaged = Packaged::new();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let read = |name: &str| std::fs::read_to_string(root.join(name)).unwrap();
    let programs = [
        ("texts", many_texts(40), false, 4096),
        ("words", read("examples/std-word-count.tes"), false, 512),
        ("table", read("examples/csv-totals.tes"), true, 3072),
    ];
    each(&programs, |(name, source, effects, limit)| {
        let mut program = packaged.program(name, source);
        program.effects = *effects;
        for backend in backends() {
            let (built, binary) = packaged.build(&program, backend);
            assert!(built.status.success(), "{name} {backend}: {built:?}");
            let frames = frames(&binary);
            let largest = frames.values().max().unwrap();
            assert!(largest <= limit, "{name} {backend}: {frames:?}");
        }
    });
}

//! The F64 functions of `std.math` in packaged native programs (bn-ckec8).
//! `tests/std_f64.rs` compares `tessera run` with the exact results.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/f64_cases.rs"]
mod f64_cases;
#[path = "support/packaged.rs"]
mod packaged;

use f64_cases::{Case, TWO, cases};
use packaged::{Packaged, Program, call, limited, text};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, process::Command};

/// The Rust backend refuses these functions.
fn program<'a>(packaged: &Packaged, name: &'a str, source: &str) -> Program<'a> {
    let mut program = packaged.program(name, source);
    program.stock = false;
    program
}

/// A program with a list for each function, and the lists.
fn all(cases: &[Case]) -> (String, String) {
    let mut lists = BTreeMap::<_, Vec<[f64; 2]>>::new();
    for case in cases.iter().filter(|case| case.result.is_some()) {
        let second = *case.inputs.get(1).unwrap_or(&0.0);
        lists
            .entry(case.name)
            .or_default()
            .push([case.inputs[0], second]);
    }
    let parameters: Vec<_> = lists
        .keys()
        .map(|name| format!("{name}s: Seq (F64, F64)"))
        .collect();
    let results: Vec<_> = lists
        .keys()
        .map(|name| {
            let inputs = if TWO.contains(name) {
                "p.0, p.1"
            } else {
                "p.0"
            };
            format!("map(p ↦ math.{name}({inputs}), {name}s)")
        })
        .collect();
    let types = vec!["Seq F64"; lists.len()].join(", ");
    let source = format!(
        "use std.math as math\n\nmain({}) → ({types}) ←\n  ({})\n",
        parameters.join(", "),
        results.join(", ")
    );
    let input: Vec<_> = lists.values().collect();
    (source, json!(input).to_string())
}

#[test]
fn every_digit_is_that_of_run() {
    let packaged = Packaged::new();
    let (source, input) = all(&cases());
    let runs = packaged.compare(&program(&packaged, "digits", &source), &[("", &input)]);
    assert!(runs[0].status.success(), "{:?}", runs[0]);
}

/// Calls the function that the first argument names.
const ANY: &str = r#"use std.math as math

main(name: String, a: F64, b: F64) → F64 ←
  if name = "exp" then math.exp(a)
  else if name = "ln" then math.ln(a)
  else if name = "log2" then math.log2(a)
  else if name = "log10" then math.log10(a)
  else if name = "sin" then math.sin(a)
  else if name = "cos" then math.cos(a)
  else if name = "tan" then math.tan(a)
  else if name = "asin" then math.asin(a)
  else if name = "acos" then math.acos(a)
  else if name = "atan" then math.atan(a)
  else if name = "tanh" then math.tanh(a)
  else if name = "atan2" then math.atan2(a, b)
  else if name = "power" then math.power(a, b)
  else if name = "remainder" then math.remainderF64(a, b)
  else math.moduloF64(a, b)
"#;

#[test]
fn a_result_that_is_not_finite_fails_as_in_run() {
    let packaged = Packaged::new();
    let mut inputs = Vec::new();
    let mut seen = BTreeMap::<_, usize>::new();
    for case in cases().iter().filter(|case| case.result.is_none()) {
        let count = seen.entry(case.name).or_default();
        *count += 1;
        if *count <= 8 {
            let second = *case.inputs.get(1).unwrap_or(&0.0);
            inputs.push(json!([case.name, case.inputs[0], second]).to_string());
        }
    }
    let failing = inputs.len();
    assert!(failing > 40, "{failing}");
    for (a, b) in [(7.5, 0.0), (-0.0, 0.0), (1e300, -0.0), (5e-324, 0.0)] {
        inputs.push(json!(["remainder", a, b]).to_string());
        inputs.push(json!(["modulo", a, b]).to_string());
    }
    let failing = inputs.len() - failing + failing;
    for (a, b) in [
        (7.5, 2.0),
        (-7.5, 2.0),
        (7.5, -2.0),
        (-90.0, 360.0),
        (1e300, 3.0),
        (1.7976931348623157e308, 5e-324),
        (-5e-324, 1.0),
        (0.0, 1.0),
        (-0.0, 1.0),
        (3.0, 1.7976931348623157e308),
    ] {
        inputs.push(json!(["remainder", a, b]).to_string());
        inputs.push(json!(["modulo", a, b]).to_string());
    }
    let inputs: Vec<_> = inputs.iter().map(|input| ("", input.as_str())).collect();
    let runs = packaged.compare(&program(&packaged, "fails", ANY), &inputs);
    for (index, run) in runs.iter().enumerate() {
        assert_eq!(run.status.success(), index >= failing, "{run:?}");
        if index < failing {
            let record = packaged::diagnostic(run);
            assert_eq!(record["class"], "arithmetic", "{record}");
            let message = record["message"].as_str().unwrap();
            assert!(message.ends_with(" is not a finite number"), "{message}");
        }
    }
}

/// The functions in each kind of place where a program can call one.
#[test]
fn they_work_wherever_a_call_can_be() {
    let packaged = Packaged::new();
    let programs: [(&str, &str, &[&str]); 9] = [
        (
            "alone",
            "use std.math (sin)\nmain(x: F64) → F64 ← sin(x)\n",
            &["[2.5]", "[1e22]"],
        ),
        (
            "constant",
            "use std.math as math\nmain() → (F64, F64) ← (math.exp(1.0), math.power(2.0, 0.5))\n",
            &["[]"],
        ),
        (
            "records",
            r#"use std.math (atan2, power)
type Polar ← ⟨radius: F64 ∥ angle: F64 ∥ text: String⟩
polar(p: (F64, F64)) → Polar ←
  radius ← sqrt(power(p.0, 2.0) + power(p.1, 2.0))
  angle ← atan2(p.1, p.0)
  ⟨radius: radius ∥ angle: angle ∥ text: f"{radius} at {angle}"⟩
main(ps: Seq (F64, F64)) → Seq Polar ← map(polar, ps)
"#,
            &[
                "[[[1.5,2.5],[-3.0,0.0],[-3.0,-0.0],[1e300,1.0]]]",
                "[[[1e200,2.0]]]",
                "[[]]",
            ],
        ),
        (
            "loops",
            r#"use std.math (ln, tanh, exp as raise)
main(xs: Seq F64, n: Int) → (F64, Seq F64, F64) ←
  total ← fold((s, x) ↦ s + ln(x), 0.0, xs)
  steps ← scan((s, x) ↦ tanh(s + x), 0.0, xs)
  (total, steps, iterate(x ↦ raise(x) ÷ 3.0, n, 0.5))
"#,
            &[
                "[[1.5,2.5,1e-300],5]",
                "[[1.5,0.0],5]",
                "[[],0]",
                "[[1e10],-1]",
            ],
        ),
        (
            "recursion",
            r#"use std.math (sin, power)
wave(xs: Seq F64) → F64 ← match xs
  [] → 0.5
  [x, ..rest] → sin(wave(rest)) + power(x + 1.0, 0.3)
main(xs: Seq F64) → F64 ← wave(xs)
"#,
            &["[[0.5]]", "[[1.0,2.0,3.0,1e20]]", "[[3.0,-5.0]]"],
        ),
        (
            "contracts",
            r#"use std.math (ln, log2)
half(x: F64) → F64
  spec
    requires ln(x) > 0.0
  ← log2(x) ÷ 2.0
main(x: F64) → F64 ← half(x)
"#,
            &["[8.0]", "[0.5]", "[0.0]", "[-1.0]"],
        ),
        (
            "unused",
            "use std.math (ln)\nmain(x: F64) → F64 ←\n  y ← ln(x)\n  if x > 1.0 then y else 0.0\n",
            &["[2.0]", "[0.5]", "[-2.0]"],
        ),
        (
            "twice",
            "use std.math (acos)\nmain(x: F64, y: F64) → F64 ← acos(x) + acos(x) + acos(y)\n",
            &["[0.5,0.25]", "[2.0,3.0]", "[0.5,3.0]"],
        ),
        (
            "maps",
            r#"use std.math (log10, asin)
use std.collections as c
main(xs: Seq F64) → (Map Int F64, Option F64) ←
  m ← fold((m, x) ↦ c.mapInsert(length(m), log10(x), m), c.mapFromEntries([]), xs)
  first ← match c.mapLookup(0, m)
    Some(v) → Some(asin(v))
    None → None
  (m, first)
"#,
            &["[[2.0,1e5]]", "[[]]", "[[1e5]]"],
        ),
    ];
    packaged::each(&programs, |(name, source, inputs)| {
        let inputs: Vec<_> = inputs.iter().map(|input| ("", *input)).collect();
        packaged.compare(&program(&packaged, name, source), &inputs);
    });
}

/// Tasks have small stacks. The list has the inputs for which `atan2` needs the
/// most, and the last input fails inside a task.
#[test]
fn a_task_can_call_them() {
    const SOURCE: &str = r#"use std.math as math
use std.task as task

angle(y, x, unit) : F64 × F64 × Unit → F64 ← math.atan2(y, x)
wave(x, unit) : F64 × Unit → F64 ← math.power(math.sin(x) + 2.0, math.ln(x))

add(s: F64, p: (F64, F64)) → F64 ←
  s + got(task.join(task.spawn(angle(p.0, p.1), []))) + got(task.join(task.spawn(wave(p.0), [])))

got(value) ← match value
  Some(number) → number
  None() → 0.0

run(ps, unit) ← fold(add, 0.0, ps)

main(ps) : Seq (F64, F64) → F64 ← task.scope(run(ps))
"#;
    let packaged = Packaged::new();
    let mut program = program(&packaged, "tasks", SOURCE);
    program.flags = &["--native-tasks"];
    let hard = cases()
        .into_iter()
        .filter(|case| case.name == "atan2" && case.origin == "core-math" && case.inputs[0] > 0.0);
    let hard: Vec<_> = hard.map(|case| case.inputs).collect();
    assert_eq!(hard.len(), 2);
    let inputs = [json!([hard]).to_string(), "[[[0.5,1.5],[-0.5,1.0]]]".into()];
    let runs = packaged.compare(
        &program,
        &inputs.each_ref().map(|input| ("", input.as_str())),
    );
    let good: Vec<_> = runs.iter().map(|run| run.status.success()).collect();
    assert_eq!(good, [true, false], "{runs:?}");
}

/// Makes `cpuid` trap in this process, and answers without FMA.
const NO_FMA: &str = r#"
#define _GNU_SOURCE
#include <fcntl.h>
#include <signal.h>
#include <stdlib.h>
#include <string.h>
#include <sys/syscall.h>
#include <ucontext.h>
#include <unistd.h>
static int allow(long on) { return syscall(SYS_arch_prctl, 0x1012, on); }
static void answer(int signal_number, siginfo_t *info, void *context) {
    greg_t *r = ((ucontext_t *)context)->uc_mcontext.gregs;
    const unsigned char *at = (const unsigned char *)r[REG_RIP];
    if (at[0] != 0x0f || at[1] != 0xa2) {
        signal(SIGSEGV, SIG_DFL);
        return;
    }
    unsigned leaf = r[REG_RAX], a = leaf, b, c = r[REG_RCX], d;
    allow(1);
    __asm__ volatile("cpuid" : "+a"(a), "=b"(b), "+c"(c), "=d"(d));
    allow(0);
    if (leaf == 1) {
        c &= ~(1u << 12);
        const char *path = getenv("NO_FMA_SEEN");
        int file = path ? open(path, O_CREAT | O_WRONLY, 0600) : -1;
        if (file >= 0) close(file);
    }
    r[REG_RAX] = a; r[REG_RBX] = b; r[REG_RCX] = c; r[REG_RDX] = d;
    r[REG_RIP] += 2;
}
__attribute__((constructor)) static void start(void) {
    struct sigaction action;
    memset(&action, 0, sizeof action);
    action.sa_sigaction = answer;
    action.sa_flags = SA_SIGINFO | SA_ONSTACK | SA_NODEFER;
    sigaction(SIGSEGV, &action, 0);
    if (allow(0) != 0) _exit(77);
}
"#;

/// The same digits on a processor without fused multiplication, for the very
/// programs: `tessera run` and each native one. Not every machine can pretend
/// that, but `processors_without_fma_give_the_same_digits` runs everywhere.
#[test]
fn programs_do_not_depend_on_fma() {
    let packaged = Packaged::new();
    let library = packaged.preload("no-fma", NO_FMA);
    let probe = Command::new("true").env("LD_PRELOAD", &library).output();
    if probe.unwrap().status.code() == Some(77) {
        eprintln!("this processor cannot make cpuid trap; nothing was compared");
        return;
    }
    let (source, input) = all(&cases());
    let program = program(&packaged, "digits", &source);
    let mut commands = Vec::new();
    let mut run = Command::new(env!("CARGO_BIN_EXE_tessera"));
    run.arg("run").arg(&program.source).arg("-");
    commands.push(("run", run));
    for backend in packaged::backends() {
        let (built, binary) = packaged.build(&program, backend);
        assert!(built.status.success(), "{built:?}");
        commands.push((backend, limited(&binary)));
    }
    for (name, mut command) in commands {
        let usual = call(&mut command, &input);
        assert!(usual.status.success(), "{name}: {usual:?}");
        let seen = packaged.dir.path().join(format!("seen-{name}"));
        command
            .env("LD_PRELOAD", &library)
            .env("NO_FMA_SEEN", &seen);
        let without = call(&mut command, &input);
        assert!(
            fs::exists(&seen).unwrap(),
            "{name} did not ask the processor"
        );
        assert_eq!(text(&without.stdout), text(&usual.stdout), "{name}");
    }
}

/// Programs of one form differ by the functions that they call and nothing else.
#[test]
fn a_program_has_only_the_functions_that_it_calls() {
    let packaged = Packaged::new();
    let size = |name: &str, body: &str| {
        let source = format!(
            "use std.math as math\nmain(x: F64, s: String) → (F64, String) ← ({body}, s)\n"
        );
        let (built, binary) = packaged.build(&program(&packaged, name, &source), "cranelift");
        assert!(built.status.success(), "{built:?}");
        fs::metadata(binary).unwrap().len()
    };
    let none = size("none", "x + math.pi()");
    let sine = size("sine", "math.sin(x)");
    let power = size("power", "math.power(x, x)");
    let all = size(
        "all",
        "math.power(math.sin(x), math.ln(x)) + math.tan(x) + math.exp(x) + math.acos(x) + math.atan(x) + math.tanh(x) + math.log10(x) + math.log2(x)",
    );
    eprintln!("none {none}, sine {sine}, power {power}, nearly all {all}");
    if std::env::var_os(packaged::distribution::TEST_FILLED).is_some() {
        return; // Those programs keep everything.
    }
    assert!(none < sine && sine < power && power + 60_000 < all);
}

#[test]
fn an_inventory_and_an_older_runtime_name_the_feature() {
    let packaged = Packaged::new();
    let program = program(
        &packaged,
        "alone",
        "use std.math (cos)\nmain(x: F64) → F64 ← cos(x)\n",
    );
    // A runtime package from before does not have the functions.
    let path = packaged.dir.path().join("requirement.json");
    let whole = fs::read_to_string(&path).unwrap();
    let mut older: Value = serde_json::from_str(&whole).unwrap();
    let features = older["identity"]["features"].as_array_mut().unwrap();
    features.retain(|feature| feature != "f64-functions");
    fs::write(&path, older.to_string()).unwrap();
    let (built, _) = packaged.build(&program, "cranelift");
    fs::write(&path, whole).unwrap();
    assert!(!built.status.success());
    let said = text(&built.stderr);
    assert!(said.contains("the F64 functions of std.math"), "{said}");
}

//! Compare packaged Cranelift and LLVM executables, and stock Rust, with the
//! interpreter.
#![allow(dead_code)] // Each suite uses part of this.

#[path = "../../examples/native-runtime-distribution.rs"]
#[allow(dead_code)]
pub mod distribution;

use serde_json::Value;
use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};

const TESSERA: &str = env!("CARGO_BIN_EXE_tessera");
const HEAP_CHECK: &str = "/usr/lib/libc_malloc_debug.so";

/// Why a build stops where `tessera run` has a larger Int (bn-1rkna).
pub const INT_LIMIT: &str =
    "this Int needs more than 64 bits, the limit of native builds; tessera run has no such limit";

/// Whether a build stopped at its limit, and nothing else is different: it
/// failed with the class and the words of the limit, and what it had written is
/// how the output of `run` begins. `run` itself must not have stopped for the
/// size of a number.
pub fn stopped_at_limit(actual: &Output, run: &Output, json: bool) -> bool {
    actual.status.code() == Some(1)
        && text(&actual.stderr).contains(INT_LIMIT)
        && (!json || diagnostic(actual)["class"] == "resource_limit")
        && run.stdout.starts_with(&actual.stdout)
        && !text(&run.stderr).contains("overflow")
        && !text(&run.stderr).contains(INT_LIMIT)
}

pub fn call(command: &mut Command, input: &str) -> Output {
    finish(start(command), input)
}

/// This returns when the program runs, which then has no open file of ours.
pub fn start(command: &mut Command) -> Child {
    command
        .env("CUDA_VISIBLE_DEVICES", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

pub fn finish(mut child: Child, input: &str) -> Output {
    if let Err(error) = child.stdin.take().unwrap().write_all(input.as_bytes()) {
        assert_eq!(error.kind(), ErrorKind::BrokenPipe, "{error}");
    }
    child.wait_with_output().unwrap()
}

/// Run a program with 4 GiB of address space and two minutes. A loop or a
/// bracket can outlast SIGTERM, so SIGKILL follows.
pub fn limited(program: &Path) -> Command {
    let mut command = Command::new("sh");
    let limits = "ulimit -v 4194304 && exec timeout -k 5 120 \"$0\" \"$@\"";
    command.args(["-c", limits]).arg(program);
    command
}

/// Cranelift, and LLVM when its helper is there.
pub fn backends() -> Vec<&'static str> {
    distribution::llvm_helper::backends()
}

pub fn diagnostic(output: &Output) -> Value {
    serde_json::from_slice(&output.stderr)
        .unwrap_or_else(|error| panic!("no JSON diagnostic: {error}\n{output:?}"))
}

pub struct Packaged {
    pub dir: tempfile::TempDir,
}

pub struct Program<'a> {
    pub name: &'a str,
    pub source: PathBuf,
    /// The entry to build when the source has no `main`.
    pub only: Option<&'a str>,
    /// Compare stock Rust too. It takes most of the time.
    pub stock: bool,
    /// Build the native executables with `--native-fusion`.
    pub fusion: bool,
    /// Build with `--native-effects`, and let every run print.
    pub effects: bool,
    /// More options for the native builds.
    pub flags: &'static [&'static str],
    /// More options for every run, such as files that it may read.
    pub grants: &'a [String],
    /// The test is about the limit of an Int, so any number of its inputs may
    /// stop a build. In others at most half do, so that a build which stops
    /// everywhere is found.
    pub at_limit: bool,
}

impl Program<'_> {
    fn select(&self, command: &mut Command) {
        if let Some(entry) = self.only {
            command.args(["--only", entry]);
        }
    }
}

impl Packaged {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let runtime = dir.path().join("runtime");
        fs::create_dir(&runtime).unwrap();
        let core =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/package_core_v1.c");
        let requirement = distribution::build_shared(&runtime, &core, "cc").unwrap();
        fs::write(dir.path().join("requirement.json"), requirement).unwrap();
        Self { dir }
    }

    pub fn build(&self, program: &Program<'_>, backend: &str) -> (Output, PathBuf) {
        let root = self.dir.path();
        let binary = root.join(format!("{}-{backend}", program.name));
        let mut command = Command::new(TESSERA);
        command.arg("build").arg(&program.source).arg("--json");
        program.select(&mut command);
        command.args(["--backend", backend, "-o"]).arg(&binary);
        if backend != "rust" {
            if program.fusion {
                command.arg("--native-fusion");
            }
            if program.effects {
                command.arg("--native-effects");
            }
            command.args(program.flags);
            // The same variable as in native_cli.rs.
            if let Ok(linker) = std::env::var("TESSERA_TEST_LINKER") {
                let linker = if linker == "absent" { "auto" } else { &linker };
                command.args(["--linker", linker]);
            }
            command.arg("--runtime-dir").arg(root.join("runtime"));
            command
                .arg("--runtime-requirement")
                .arg(root.join("requirement.json"));
        }
        (call(&mut command, ""), binary)
    }

    /// Build the program once per backend and compare every input. Returns
    /// the interpreter's JSON run of each input.
    pub fn compare(&self, program: &Program<'_>, cases: &[(&str, &str)]) -> Vec<Output> {
        self.compare_counted(program, cases).0
    }

    /// The same, and how many inputs stopped a native build at its limit.
    pub fn compare_counted(
        &self,
        program: &Program<'_>,
        cases: &[(&str, &str)],
    ) -> (Vec<Output>, usize) {
        let name = program.name;
        let stock = program.stock.then_some("rust");
        let binaries: Vec<_> = stock
            .into_iter()
            .chain(distribution::llvm_helper::backends())
            .map(|backend| {
                let (built, binary) = self.build(program, backend);
                assert!(built.status.success(), "{name} {backend}: {built:?}");
                (backend, binary)
            })
            .collect();
        // Inputs at which a native build stopped at the limit.
        let limited_runs = std::cell::Cell::new(0);
        let compare = |&(dims, input): &(&str, &str), json: bool| {
            let mut at_limit = false;
            let options = |command: &mut Command| {
                if !dims.is_empty() {
                    command.args(["--dims", dims]);
                }
                if json {
                    command.arg("--json");
                }
                if program.effects {
                    command.arg("--stdout");
                }
                command.args(program.grants);
            };
            let mut reference = limited(Path::new(TESSERA));
            reference.arg("run").arg(&program.source).arg("-");
            program.select(&mut reference);
            options(&mut reference);
            let expected = call(&mut reference, input);
            for (backend, binary) in &binaries {
                let stock = *backend == "rust";
                // Stock text omits the file (bn-3fa3), and stock builds fail
                // on an Err from an entry other than main (bn-3h4r).
                let returned = text(&expected.stdout).starts_with("⟨result: Err(");
                if stock && (!json || program.only.is_some() && returned) {
                    continue;
                }
                let mut command = limited(binary);
                options(&mut command);
                if !stock && Path::new(HEAP_CHECK).exists() {
                    command.env("LD_PRELOAD", HEAP_CHECK);
                    let tunables = "glibc.malloc.check=3:glibc.malloc.perturb=165";
                    command.env("GLIBC_TUNABLES", tunables);
                }
                let actual = call(&mut command, input);
                let context = format!("{name} {backend} dims={dims:?} {input:?} json={json}");
                if stopped_at_limit(&actual, &expected, json) {
                    at_limit |= json && !stock;
                    continue;
                }
                assert_eq!(
                    (actual.status.code(), text(&actual.stdout)),
                    (expected.status.code(), text(&expected.stdout)),
                    "{context}: {}",
                    text(&actual.stderr)
                );
                if stock && !expected.status.success() {
                    // Stock Rust orders the fields differently.
                    let (actual, mut expected) = (diagnostic(&actual), diagnostic(&expected));
                    known_stock_gap(&actual, &mut expected);
                    assert_eq!(actual, expected, "{context}");
                } else {
                    assert_eq!(text(&actual.stderr), text(&expected.stderr), "{context}");
                }
            }
            limited_runs.set(limited_runs.get() + usize::from(at_limit));
            expected
        };
        // Text output differs from JSON only in how a failure prints, so one
        // success is enough to compare in both modes.
        let mut printed = false;
        let runs: Vec<_> = cases
            .iter()
            .map(|case| {
                let expected = compare(case, true);
                if !expected.status.success() || !printed {
                    compare(case, false);
                    printed |= expected.status.success();
                }
                expected
            })
            .collect();
        let limited_runs = limited_runs.get();
        if limited_runs > 0 {
            let all = cases.len();
            println!("{name}: {limited_runs} of {all} inputs stop a build at 64 bits");
            assert!(program.at_limit || 2 * limited_runs <= all + 1, "{name}");
        }
        (runs, limited_runs)
    }

    /// Every native backend must refuse with this operation and message, and
    /// leave no executable, while the interpreter runs the program.
    pub fn refuses(&self, program: &Program<'_>, input: (&str, &str), expected: (&str, &str)) {
        let name = program.name;
        let mut reference = Command::new(TESSERA);
        reference.arg("run").arg(&program.source).arg("-");
        if !input.0.is_empty() {
            reference.args(["--dims", input.0]);
        }
        let reference = call(&mut reference, input.1);
        assert!(reference.status.success(), "{name}: {reference:?}");
        for backend in distribution::llvm_helper::backends() {
            let (built, binary) = self.build(program, backend);
            assert_eq!(built.status.code(), Some(1), "{name} {backend}: {built:?}");
            assert!(built.stdout.is_empty() && !binary.exists(), "{name}");
            let failure = diagnostic(&built);
            assert_eq!(failure["class"], "unsupported_target", "{name}: {failure}");
            assert_eq!(failure["operation"], expected.0, "{name}: {failure}");
            let message = failure["message"].as_str().unwrap();
            assert!(message.contains(expected.1), "{name}: {message}");
        }
    }

    /// A library to preload into a program.
    pub fn preload(&self, name: &str, code: &str) -> PathBuf {
        let root = self.dir.path();
        let [source, library] = ["c", "so"].map(|end| root.join(format!("{name}.{end}")));
        fs::write(&source, code).unwrap();
        let mut cc = Command::new("cc");
        cc.args(["-O1", "-w", "-shared", "-fPIC", "-o"]);
        let compiled = call(cc.arg(&library).arg(&source), "");
        assert!(compiled.status.success(), "{compiled:?}");
        library
    }

    pub fn program<'a>(&self, name: &'a str, text: &str) -> Program<'a> {
        let source = self.dir.path().join(format!("{name}.tes"));
        fs::write(&source, text).unwrap();
        Program {
            name,
            source,
            only: None,
            // Only the launcher differs then, which stock Rust does not use.
            stock: std::env::var_os(distribution::TEST_INLINED).is_none(),
            fusion: false,
            effects: false,
            flags: &[],
            grants: &[],
            at_limit: false,
        }
    }
}

/// Stock Rust omits where the JSON parser stopped, and which argument has an
/// unknown extent (bn-299a8). Only the text that it omits is not compared.
fn known_stock_gap(actual: &Value, expected: &mut Value) {
    let (Some(given), Some(full)) = (actual["message"].as_str(), expected["message"].as_str())
    else {
        return;
    };
    let shorter = match full.split_once(": ") {
        Some((json @ "expected a JSON argument array", _)) => json,
        Some((at, extent))
            if at.starts_with("argument ") && extent.starts_with("cannot infer Nat ") =>
        {
            extent
        }
        _ => return,
    };
    if given == shorter {
        expected["message"] = given.into();
    }
}

pub fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap()
}

/// Programs are independent, and most of their time is one stock build.
pub fn each<T: Sync>(items: &[T], check: impl Fn(&T) + Sync) {
    spread(items, 4, check);
}

/// Do this for the items, so many at a time. They begin in order, and so do the
/// results.
pub fn spread<T: Sync, R: Send>(
    items: &[T],
    threads: usize,
    work: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let some = || {
        let mut done = Vec::new();
        loop {
            let at = next.fetch_add(1, Ordering::Relaxed);
            let Some(item) = items.get(at) else {
                return done;
            };
            done.push((at, work(item)));
        }
    };
    let mut done = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..threads).map(|_| scope.spawn(some)).collect();
        let done = threads.into_iter().map(|thread| thread.join());
        done.flat_map(|done| done.unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
            .collect::<Vec<_>>()
    });
    done.sort_by_key(|(at, _)| *at);
    done.into_iter().map(|(_, result)| result).collect()
}

/// LLVM if its helper has been built, else Cranelift.
#[allow(dead_code)]
pub fn optimized() -> &'static str {
    distribution::llvm_helper::backends().pop().unwrap()
}

//! Random well-typed programs give the same value, or stop with the same report, in
//! `tessera run` and in native builds (bn-7uex7). `examples/random-programs.rs` does
//! this for as long as you like, and makes what it finds smaller.
#![cfg(all(
    feature = "native-images",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;
#[path = "support/random_programs/mod.rs"]
mod random_programs;

use random_programs::{
    compare::{Other, Report, Tools},
    trial,
};
use std::{fs, path::Path, process::Command};

const TESSERA: &str = env!("CARGO_BIN_EXE_tessera");

/// Small files, because each `run` of this unoptimized compiler reads all of one. The
/// seeds run at once, because a single one often waits for one build.
fn trials(backend: &'static str, seeds: std::ops::Range<u64>) -> Report {
    let dir = tempfile::tempdir().unwrap();
    let tools = Tools {
        tessera: TESSERA.into(),
        other: Other::Backend(backend),
        dir: dir.path().into(),
        threads: 2,
    };
    let mut total = Report::default();
    std::thread::scope(|scope| {
        let start = |seed| {
            let tools = &tools;
            scope.spawn(move || trial(tools, seed, 8, 4))
        };
        let running: Vec<_> = seeds.map(start).collect();
        for report in running {
            total.add(report.join().unwrap());
        }
    });
    let found: Vec<_> = total.differences.iter().chain(&total.twins).collect();
    if let Some(first) = found.first() {
        let small = tools.smaller((*first).clone(), 300);
        panic!(
            "{backend}: {} differences; the first:\n{}",
            found.len(),
            small.show()
        );
    }
    let verdicts = &total.verdicts;
    assert!(verdicts.is_empty(), "{backend}: {}", verdicts.join("\n"));
    total
}

/// Enough programs have to run, or the comparison says nothing. Over 240 seeds
/// `check` accepts 86 in 100 functions, 97 in 100 of those build, and 69 in 100 runs
/// give a value. Any change of the generator gives other programs, so a sample must be
/// large enough to meet the marks by itself: about 1 in 100 samples of eight seeds
/// misses one, and 12 in 100 of three seeds.
fn meets_the_marks(total: &Report) {
    let [accepted, built, values] = total.shares();
    let good = accepted > 70.0 && built > 90.0 && (55.0..90.0).contains(&values);
    assert!(good, "{}", total.show());
    // Without these, nothing would say that recursion and tasks are still tried.
    for name in ["a recursive function", "task.spawn"] {
        let values = total.reached.get(name).map_or(0, |[values, _]| *values);
        assert!(values > 0, "no value came through {name}\n{}", total.show());
    }
}

#[test]
fn cranelift_agrees_with_run() {
    meets_the_marks(&trials("cranelift", 100..108));
}

#[test]
fn llvm_agrees_with_run() {
    if packaged::backends().contains(&"llvm") {
        meets_the_marks(&trials("llvm", 200..208));
    }
}

/// Programs that showed a difference once. Each `NAME.tes` has a `NAME.json` with
/// one input on each line.
#[test]
fn kept_programs_agree() {
    let folder = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/random-programs"
    ));
    let builds = tempfile::tempdir().unwrap();
    let mut seen = 0;
    for entry in fs::read_dir(folder).unwrap() {
        let source = entry.unwrap().path();
        if source
            .extension()
            .is_none_or(|extension| extension != "tes")
        {
            continue;
        }
        seen += 1;
        let program = source.to_str().unwrap();
        let inputs = fs::read_to_string(source.with_extension("json")).unwrap();
        for backend in packaged::backends() {
            let binary = builds.path().join(format!("{seen}-{backend}"));
            let mut build = Command::new(TESSERA);
            build
                .args(["build", program, "--backend", backend, "-o"])
                .arg(&binary);
            let built = packaged::call(&mut build, "");
            assert!(
                built.status.success(),
                "{program}: {}",
                packaged::text(&built.stderr)
            );
            for input in inputs.lines() {
                let run = packaged::call(
                    Command::new(TESSERA).args(["run", program, "-", "--json"]),
                    input,
                );
                let native = packaged::call(Command::new(&binary).args(["-", "--json"]), input);
                assert_eq!(native, run, "{program} {backend} {input}");
            }
        }
    }
    assert!(seen > 0);
}

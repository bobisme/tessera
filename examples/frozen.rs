//! Build both sides of the frozen comparison in one disposable Rust crate.
use std::{fmt::Write, fs, process::Command};
use tessera::composite::Program;
#[allow(dead_code)]
mod base {
    include!("../performance/frozen/base.rs");
}
fn main() {
    let dir = std::path::Path::new("target/frozen");
    fs::create_dir_all(dir).unwrap();
    let mut main = String::from("include!(\"../../performance/frozen/base.rs\");\n");
    let mut calls = String::from("fn main(){let mut passed=0;\n");
    let mut supported = 0;
    let mut programs = Vec::new();
    let mut training = Vec::new();
    let train = std::env::args().nth(1).as_deref() == Some("--train");
    for (i, row) in include_str!("../performance/frozen/cases.txt")
        .lines()
        .enumerate()
    {
        let [name, body, expr] = row.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let src = format!("report(x) ←\n  {}\n", body.replace("; ", "\n  "));
        fs::write(dir.join(format!("{name}.tes")), &src).unwrap();
        let p = match Program::parse(&src) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("{name} parse: {e}");
                continue;
            }
        };
        let code = match p.rust() {
            Ok(c) => c,
            Err(e) => {
                eprintln!("{name} export: {e}");
                continue;
            }
        };
        let xs = base::input(name, 512);
        let direct = p.reference(&xs).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(p.run(&xs).unwrap(), direct, "{name}");
        let fmt = if expr.starts_with("variance(") || expr.ends_with("as f64}") {
            "{}"
        } else {
            "{:?}"
        };
        fs::write(dir.join(format!("m{i}.rs")), code).unwrap();
        writeln!(main, "mod m{i};").unwrap();
        writeln!(calls,"passed+=trial({name:?},|x|format!(\"⟨result: {fmt}⟩\",{expr}),m{i}::kernel,{direct:?}) as usize;").unwrap();
        supported += 1;
        if train {
            // A separate, non-overlapping continuation of the generator.
            let mut data = base::input(name, 8192);
            training.push((i, name, data.split_off(4352)));
        }
        programs.push(p);
    }
    if train {
        let batch = programs
            .iter()
            .zip(&training)
            .map(|(p, (_, _, xs))| (p, xs.as_slice()))
            .collect::<Vec<_>>();
        let choices = Program::train(&batch).unwrap();
        for ((p, (i, name, _)), plan) in programs.iter().zip(training).zip(choices) {
            eprintln!("{name}\t{plan:?}");
            fs::write(dir.join(format!("m{i}.rs")), p.rust_for(plan).unwrap()).unwrap();
        }
    }
    fs::write(
        dir.join("Algebra.lean"),
        Program::algebra(&programs).unwrap(),
    )
    .unwrap();
    writeln!(
        calls,
        "eprintln!(\"{{passed}}/50 within 2x; {supported} supported\");}}"
    )
    .unwrap();
    fs::write(dir.join("trial.rs"), main + &calls).unwrap();
    assert!(
        Command::new("rustc")
            .current_dir(dir)
            .args([
                "--edition=2024",
                "-Ctarget-cpu=native",
                "-O",
                "-Adead_code",
                "trial.rs"
            ])
            .status()
            .unwrap()
            .success()
    );
    assert!(Command::new(dir.join("trial")).status().unwrap().success());
}

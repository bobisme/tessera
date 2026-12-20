//! Built twice by run.py, with the unchanged and current Tessera libraries.
use std::{fmt::Write as _, fs, path::Path};
use tessera::{ExecutionFailure, Graph, RunOutput, Value, composite::Program};

include!("batch.rs");

#[allow(dead_code)]
mod frozen {
    include!("../frozen/base.rs");
}

fn generate(dir: &Path) {
    let mut worker = String::from("include!(\"batch.rs\");\ninclude!(\"base.rs\");\n");
    let mut trials = String::from("const TRIALS: &[Trial] = &[\n");
    for (index, row) in include_str!("../frozen/cases.txt").lines().enumerate() {
        let [name, body, expression] = row.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let source = format!("report(x) ←\n  {}\n", body.replace("; ", "\n  "));
        let program = Program::parse(&source).unwrap_or_else(|error| panic!("{name}: {error}"));
        let code = program
            .rust()
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        let inputs = frozen::input(name, 12_288);
        for xs in [&inputs[..512], &inputs[..4096], &inputs[8192..]] {
            assert_eq!(
                program.run(xs).unwrap(),
                program.reference(xs).unwrap(),
                "{name}"
            );
        }
        fs::write(dir.join(format!("m{index}.rs")), code).unwrap();
        writeln!(worker, "mod m{index};").unwrap();
        let style = if expression.starts_with("variance(") || expression.ends_with("as f64}") {
            "{}"
        } else {
            "{:?}"
        };
        writeln!(
            trials,
            "({name:?}, m{index}::kernel, |x| format!(\"⟨result: {style}⟩\", {expression})),"
        )
        .unwrap();
    }
    fs::write(
        dir.join("native.rs"),
        worker + &trials + "];\n" + include_str!("native.rs"),
    )
    .unwrap();
    fs::write(dir.join("batch.rs"), include_str!("batch.rs")).unwrap();
    // Reuse the frozen reference functions without its original trial driver.
    fs::write(
        dir.join("base.rs"),
        include_str!("../frozen/base.rs")
            .split_once('\n')
            .unwrap()
            .1
            .split_once("\nfn batch(")
            .unwrap()
            .0,
    )
    .unwrap();
}

type ResultValue = Result<RunOutput<String>, ExecutionFailure>;

#[inline(never)]
fn ordinary(graph: &Graph, xs: &[i64]) -> ResultValue {
    graph.run_with_failure(black_box(xs).to_vec(), false, Value::to_string)
}

fn describe(result: ResultValue) -> String {
    match result {
        Ok(value) => format!("ok:{value}"),
        Err(error) => format!("err:{error:?}"),
    }
}

#[cfg(observation)]
mod observed;

fn main() {
    if let Some(dir) = std::env::args_os().nth(1) {
        generate(Path::new(&dir));
        return;
    }
    let sum = tessera::parse("sum3(x) ← sum x").unwrap();
    let day = tessera::parse(include_str!("../../examples/day1.tes")).unwrap();
    #[cfg(observation)]
    let mut counters = observed::Counters::new(&sum);
    serve(|workload, input, mode, timed| {
        if workload == "empty" {
            let (ns, calls) = batch(
                || {
                    black_box(black_box(&[1_i64, 2, 3]));
                },
                timed,
            );
            return format!("{ns}\t{calls}\t0\t0\t0");
        }
        let (graph, xs): (_, &[i64]) = match (workload, input) {
            ("sum", "ok") => (&sum, &[1, 2, 3]),
            ("day1", "ok") => (&day, &[1, 2, 3]),
            ("day1", "error") => (&day, &[1, 1, 2]),
            _ => panic!("unknown graph fixture"),
        };
        if mode == "off" {
            if !timed {
                return describe(ordinary(graph, xs));
            }
            let (ns, calls) = batch(
                || {
                    drop(black_box(ordinary(graph, xs)));
                },
                true,
            );
            return format!("{ns}\t{calls}\t0\t0\t0");
        }
        #[cfg(observation)]
        return observed::measure(&mut counters, graph, xs, mode, timed);
        #[cfg(not(observation))]
        panic!("unknown baseline mode {mode}");
    });
}

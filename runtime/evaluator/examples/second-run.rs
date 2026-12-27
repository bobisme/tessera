//! `second-run SOURCE [ENTRY]` reads the input of a program and runs it with the
//! evaluator alone, for `tests/evaluator.rs`. A native program will read its plan
//! instead of the source.
use std::{io::Read, process::ExitCode};
use tessera_evaluator::{
    modules::Project,
    second_run::{Input, SYMBOLS, run},
};

fn main() -> ExitCode {
    let path = std::env::args().nth(1).expect("a source");
    let entry = std::env::args().nth(2);
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text).unwrap();
    let project = Project::load(&path).unwrap();
    let linked = match entry {
        Some(entry) => project.link_entry(Some(&entry), false),
        None => project.link(),
    };
    let program = linked.unwrap().composite_program_with_failure().unwrap();
    let input = Input {
        text: &text,
        dims: "",
    };
    match run(&program, input, [None; SYMBOLS.len()], None) {
        Ok((output, warnings)) => {
            for warning in warnings {
                eprintln!("{warning}");
            }
            println!("{}", output.trim_end());
            ExitCode::SUCCESS
        }
        Err(failure) => {
            eprintln!("{}", failure.message);
            ExitCode::FAILURE
        }
    }
}

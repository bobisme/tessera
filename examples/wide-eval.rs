//! The second run of a native program, as a program of its own (bn-ox7c5,
//! never to merge). wide-eval SOURCE [--json] reads the input from stdin.
use std::io::Read;
use tessera::modules::Project;

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let json = args.iter().any(|arg| arg == "--json");
    let source = std::fs::read_to_string(&args[0]).unwrap();
    let mut raw = String::new();
    std::io::stdin().read_to_string(&mut raw).unwrap();
    let linked = Project::from_stdin(source).and_then(|p| p.link());
    let linked = linked.expect("the build accepted this source");
    let program = linked.trial_program().expect("the build accepted this source");
    let result = if program.scalar_inputs() {
        program.run_scalar_entry(&raw).map(|(output, _)| output)
    } else {
        let xs: Vec<i64> = raw.split_whitespace().map(|w| w.parse().unwrap()).collect();
        program.run_with_failure(&xs, false)
    };
    match result {
        Ok(text) => println!("{}", text.trim_end()),
        Err(failure) => {
            if json {
                eprintln!("{{\"class\":\"{}\",\"message\":{:?}}}", failure.class.as_str(), failure.message);
            } else {
                eprintln!("{}", failure.message);
            }
            std::process::exit(1);
        }
    }
}

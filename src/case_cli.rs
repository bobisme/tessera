use std::{fs, io::Read};
use tessera::cases::{Case, MAX_CASE_BYTES, PublicSource};

const USAGE: &str = "usage: tessera case generate PROGRAM.tes --public [--draw N]\n       tessera case (replay|shrink) PROGRAM.tes CASE.json --public";

pub fn run(args: &[String]) -> Result<String, String> {
    let (command, program, case, draw) = match args {
        [cmd, program, grant] if cmd == "generate" && grant == "--public" => {
            (cmd.as_str(), program, None, None)
        }
        [cmd, program, grant, flag, draw]
            if cmd == "generate" && grant == "--public" && flag == "--draw" =>
        {
            let draw = draw.parse().map_err(|_| "invalid generator draw index")?;
            (cmd.as_str(), program, None, Some(draw))
        }
        [cmd, program, path, grant]
            if matches!(cmd.as_str(), "replay" | "shrink") && grant == "--public" =>
        {
            (cmd.as_str(), program, Some(load_case(path)?), None)
        }
        _ => return Err(USAGE.into()),
    };
    let source = PublicSource::load(program)?;
    match case {
        None => Case::generate(&source, draw)?.to_json(),
        Some(case) if command == "shrink" => case.shrink(&source)?.to_json(),
        Some(case) => {
            case.replay(&source)?;
            Ok(if case.is_minimized() {
                "Reproduced expected failure for the original and minimized inputs."
            } else {
                "Reproduced expected failure for the original input."
            }
            .into())
        }
    }
}

fn load_case(path: &str) -> Result<Case, String> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|_| "could not open case file")?
        .take(MAX_CASE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "could not read case file")?;
    Case::from_json(&bytes)
}

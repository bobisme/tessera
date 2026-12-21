use std::path::Path;
use tessera::modules::context::{self, Query};

pub const USAGE: &str = "tessera context PATH (SYMBOL | --at LINE:COLUMN | --failure ID) [--budget N] [--cursor CURSOR]";

pub fn run(args: &[String]) -> Result<String, String> {
    if matches!(args, [flag] if flag == "--help") {
        return Ok(format!("usage: {USAGE}"));
    }
    let [path, selector, tail @ ..] = args else {
        return Err(format!("usage: {USAGE}"));
    };
    let (query, tail) = match (selector.as_str(), tail) {
        ("--at", [position, rest @ ..]) => (Query::position(position)?, rest),
        ("--failure", [id, rest @ ..]) => (Query::Failure(id), rest),
        (symbol, _) if !symbol.starts_with('-') => (Query::symbol(symbol)?, tail),
        _ => return Err(format!("usage: {USAGE}")),
    };
    let mut budget = None;
    let mut cursor = None;
    let mut flags = tail.iter();
    while let Some(flag) = flags.next() {
        match flag.as_str() {
            "--budget" if budget.is_none() => {
                budget = Some(
                    flags
                        .next()
                        .and_then(|n| n.parse().ok())
                        .ok_or("expected a positive integer after --budget")?,
                );
            }
            "--cursor" if cursor.is_none() => {
                cursor = Some(flags.next().ok_or("expected a context cursor")?.as_str());
            }
            _ => return Err(format!("usage: {USAGE}")),
        }
    }
    context::retrieve(Path::new(path), query, budget.unwrap_or(1200), cursor)
}

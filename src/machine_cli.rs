use tessera::modules::machine::{self, Options, Query};

pub const USAGE: &str = "tessera machine inspect PATH [--step NAME] [--initial NAME] [--terminal NAME] [--event-field NAME] [--to CASE --max-depth N --max-steps N [--from CASE] [--events NAME]]";

pub fn run(args: &[String]) -> Result<String, String> {
    if matches!(args, [flag] if flag == "--help") {
        return Ok(format!("usage: {USAGE}"));
    }
    let [command, path, flags @ ..] = args else {
        return Err(format!("usage: {USAGE}"));
    };
    if command != "inspect" || path.starts_with('-') {
        return Err(format!("usage: {USAGE}"));
    }
    let mut options = Options::default();
    let (mut from, mut to, mut events) = (None, None, None);
    let (mut max_depth, mut max_steps) = (None, None);
    let mut seen = std::collections::BTreeSet::new();
    for pair in flags.chunks(2) {
        let [flag, name] = pair else {
            return Err(format!("expected a value after {}", pair[0]));
        };
        if !seen.insert(flag) {
            return Err(format!("duplicate machine inspect option {flag}"));
        }
        let limit = match flag.as_str() {
            "--max-depth" => Some(&mut max_depth),
            "--max-steps" => Some(&mut max_steps),
            _ => None,
        };
        if let Some(limit) = limit {
            *limit = Some(
                name.parse()
                    .map_err(|_| format!("{flag} requires a nonnegative integer"))?,
            );
            continue;
        }
        if !tessera::source::identifier(name) {
            return Err(format!("usage: {USAGE}"));
        }
        match flag.as_str() {
            "--step" => options.step = name,
            "--initial" => options.initial = name,
            "--terminal" => options.terminal = name,
            "--event-field" => options.event_field = Some(name),
            "--from" => from = Some(name.as_str()),
            "--to" => to = Some(name.as_str()),
            "--events" => events = Some(name.as_str()),
            _ => return Err(format!("usage: {USAGE}")),
        }
    }
    let report = match (to, max_depth, max_steps) {
        (Some(to), Some(max_depth), Some(max_steps)) => machine::inspect_reachability(
            path,
            options,
            Query {
                from,
                to,
                events,
                max_depth,
                max_steps,
            },
        )?,
        (None, None, None) if from.is_none() && events.is_none() => {
            machine::inspect(path, options)?
        }
        _ => return Err("a reachability query requires --to, --max-depth and --max-steps".into()),
    };
    serde_json::to_string_pretty(&report).map_err(|e| e.to_string())
}

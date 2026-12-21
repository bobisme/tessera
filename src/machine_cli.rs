use tessera::modules::machine::{self, InvariantQuery, MonitorQuery, Options, Query};

pub const USAGE: &str = "\
tessera machine inspect PATH [--to CASE --max-depth N --max-steps N [--from CASE] [--events NAME]]
tessera machine check PATH --invariant NAME --max-depth N --max-steps N [--events NAME]
tessera machine monitor PATH --monitor NAME --history NAME --max-steps N
All commands accept [--step NAME] [--initial NAME] [--terminal NAME] [--event-field NAME]";

pub fn run(args: &[String]) -> Result<String, String> {
    if matches!(args, [flag] if flag == "--help") {
        return Ok(format!("usage: {USAGE}"));
    }
    let [command, path, flags @ ..] = args else {
        return Err(format!("usage: {USAGE}"));
    };
    if !matches!(command.as_str(), "inspect" | "check" | "monitor") || path.starts_with('-') {
        return Err(format!("usage: {USAGE}"));
    }
    let mut options = Options::default();
    let (mut from, mut to, mut events) = (None, None, None);
    let (mut invariant, mut monitor, mut history) = (None, None, None);
    let (mut max_depth, mut max_steps) = (None, None);
    let mut seen = std::collections::BTreeSet::new();
    for pair in flags.chunks(2) {
        let [flag, name] = pair else {
            return Err(format!("expected a value after {}", pair[0]));
        };
        if !seen.insert(flag) {
            return Err(format!("duplicate machine {command} option {flag}"));
        }
        let limit = match flag.as_str() {
            "--max-depth" if command != "monitor" => Some(&mut max_depth),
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
            "--from" if command == "inspect" => from = Some(name.as_str()),
            "--to" if command == "inspect" => to = Some(name.as_str()),
            "--events" if command != "monitor" => events = Some(name.as_str()),
            "--invariant" if command == "check" => invariant = Some(name.as_str()),
            "--monitor" if command == "monitor" => monitor = Some(name.as_str()),
            "--history" if command == "monitor" => history = Some(name.as_str()),
            _ => return Err(format!("usage: {USAGE}")),
        }
    }
    let report = match (command.as_str(), to, max_depth, max_steps) {
        ("inspect", Some(to), Some(max_depth), Some(max_steps)) => machine::inspect_reachability(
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
        ("inspect", None, None, None) if from.is_none() && events.is_none() => {
            machine::inspect(path, options)?
        }
        ("inspect", ..) => {
            return Err("a reachability query requires --to, --max-depth and --max-steps".into());
        }
        ("check", _, Some(max_depth), Some(max_steps)) if let Some(invariant) = invariant => {
            machine::check_invariant(
                path,
                options,
                InvariantQuery {
                    invariant,
                    events,
                    max_depth,
                    max_steps,
                },
            )?
        }
        ("monitor", _, _, Some(max_steps))
            if let (Some(monitor), Some(history)) = (monitor, history) =>
        {
            machine::monitor_history(
                path,
                options,
                MonitorQuery {
                    monitor,
                    history,
                    max_steps,
                },
            )?
        }
        _ => return Err(format!("usage: {USAGE}")),
    };
    serde_json::to_string_pretty(&report).map_err(|e| e.to_string())
}
